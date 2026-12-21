use std::cell::RefCell;
use std::io;

use crate::api::client::{ApiClient, ConnectionTarget};
use crate::client::endpoint::{EndpointCatalog, TransportProfile};
#[cfg(test)]
use crate::client::endpoint::{SavedSocketEndpoint, SavedSshEndpoint};

thread_local! {
    // CLI dispatch is synchronous. Scope routing to this command, never the runtime or TUI.
    static TARGET: RefCell<Option<MachineTarget>> = const { RefCell::new(None) };
}

/// A saved machine resolved for one CLI command. Routing talks to the
/// transport provider interface only; the one SSH-specific path left is
/// its API bridge with stale-metadata recovery.
pub(super) type ResolvedMachine = TransportProfile;

enum MachineBridge {
    Ssh(Box<crate::remote::SavedSshApiBridge>),
    Command(crate::client::endpoint::CommandBridge),
}

impl MachineBridge {
    fn socket_path(&self) -> &std::path::Path {
        match self {
            Self::Ssh(bridge) => bridge.socket_path(),
            Self::Command(bridge) => bridge.socket_path(),
        }
    }
}

struct MachineTarget {
    profile: ResolvedMachine,
    bridge: Option<MachineBridge>,
    #[cfg(test)]
    client_override: Option<ApiClient>,
}

struct TargetScope(Option<MachineTarget>);

impl Drop for TargetScope {
    fn drop(&mut self) {
        TARGET.with(|target| *target.borrow_mut() = self.0.take());
    }
}

pub(super) fn maybe_run(args: &[String]) -> Option<io::Result<super::CommandOutcome>> {
    let (selector, args) = match parse_machine_prefix(args) {
        Ok(Some(target)) => target,
        Ok(None) => return None,
        Err(error) => return Some(usage_error(error)),
    };
    Some((|| {
        if let Err(error) = validate_machine_command(&args) {
            return usage_error(error);
        }
        if super::spec::print_requested_help(&args)? {
            return Ok(super::CommandOutcome::Handled(0));
        }
        let catalog = EndpointCatalog::load_profiles().map_err(io::Error::other)?;
        let profile = match resolve_machine(&catalog, &selector) {
            Ok(profile) => profile,
            Err(error) => return usage_error(error),
        };
        let _scope = TARGET.with(|target| {
            TargetScope(target.replace(Some(MachineTarget {
                profile,
                bridge: None,
                #[cfg(test)]
                client_override: None,
            })))
        });
        super::maybe_run(&args)
    })())
}

fn usage_error(error: String) -> io::Result<super::CommandOutcome> {
    eprintln!("error: {error}");
    Ok(super::CommandOutcome::Handled(2))
}

pub(super) fn is_remote() -> bool {
    TARGET.with(|target| target.borrow().is_some())
}

pub(super) fn api_client() -> io::Result<ApiClient> {
    TARGET.with(|target| {
        let mut target = target.borrow_mut();
        let Some(target) = target.as_mut() else {
            return Ok(ApiClient::local());
        };
        #[cfg(test)]
        if let Some(client) = &target.client_override {
            return Ok(client.clone());
        }
        if let Some(path) = target.profile.direct_api_socket() {
            return Ok(ApiClient::for_target(ConnectionTarget::SocketPath(path)));
        }
        if let ResolvedMachine::Command(profile) = &target.profile {
            if target.bridge.is_none() {
                target.bridge = Some(MachineBridge::Command(
                    crate::client::endpoint::CommandBridge::start(
                        &profile.label,
                        &profile.command,
                        crate::client::endpoint::BridgeKind::Api,
                    )
                    .map_err(|error| {
                        io::Error::new(
                            error.kind(),
                            format!("machine '{}': {error}", profile.label),
                        )
                    })?,
                ));
            }
            let bridge = target
                .bridge
                .as_ref()
                .ok_or_else(|| io::Error::other("machine bridge unavailable"))?;
            return Ok(ApiClient::for_target(ConnectionTarget::SocketPath(
                bridge.socket_path().to_owned(),
            )));
        }
        let ResolvedMachine::Ssh(profile) = &target.profile else {
            return Err(io::Error::other("machine bridge unavailable"));
        };
        if target.bridge.is_none() {
            target.bridge = Some(MachineBridge::Ssh(Box::new(
                crate::remote::SavedSshApiBridge::start(
                    profile.id.as_str(),
                    &profile.target,
                    &profile.session,
                    true,
                    true,
                )
                .map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!("machine '{}': {error}", profile.label),
                    )
                })?,
            )));
        }
        let bridge = target
            .bridge
            .as_ref()
            .ok_or_else(|| io::Error::other("machine bridge unavailable"))?;
        Ok(ApiClient::for_target(ConnectionTarget::SocketPath(
            bridge.socket_path().to_owned(),
        )))
    })
}

pub(super) fn server_status(
    client: &ApiClient,
) -> Result<crate::api::RuntimeStatus, crate::api::client::ApiClientError> {
    let probe = || {
        if is_remote() {
            client.status_with_timeout(std::time::Duration::from_secs(15))
        } else {
            client.status()
        }
    };
    let error = match probe() {
        Ok(status) => return Ok(status),
        Err(error) => error,
    };
    // Only this read-only probe may rediscover and retry. Requests that follow
    // the probe must never be replayed after an ambiguous SSH failure.
    TARGET.with(|target| {
        let mut target = target.borrow_mut();
        let Some(target) = target.as_mut() else {
            return Err(error);
        };
        let Some(MachineBridge::Ssh(bridge)) = target.bridge.as_ref() else {
            return Err(error);
        };
        let failure = bridge.reported_failure();
        let stale_metadata = bridge.used_cached_metadata
            && failure
                .as_ref()
                .is_some_and(crate::remote::SavedSshApiBridge::stale_metadata_failure);
        if !bridge.can_retry || (!stale_metadata && !bridge.recover_transport()) {
            return Err(failure.map(Into::into).unwrap_or(error));
        }
        if stale_metadata {
            bridge.invalidate_metadata();
        }
        let ResolvedMachine::Ssh(profile) = &target.profile else {
            return Err(error);
        };
        let (id, ssh_target, session) = (
            profile.id.as_str().to_owned(),
            profile.target.clone(),
            profile.session.clone(),
        );
        target.bridge.take();
        target.bridge = Some(MachineBridge::Ssh(Box::new(
            crate::remote::SavedSshApiBridge::start(
                &id,
                &ssh_target,
                &session,
                !stale_metadata,
                false,
            )?,
        )));
        Ok(())
    })?;
    probe()
}

pub(super) fn remote_error(error: io::Error) -> io::Error {
    TARGET.with(|target| {
        let target = target.borrow();
        let Some(target) = target.as_ref() else {
            return error;
        };
        let error = match target.bridge.as_ref() {
            Some(MachineBridge::Ssh(bridge)) => bridge.reported_failure().unwrap_or(error),
            Some(MachineBridge::Command(bridge)) => {
                let tail = bridge.stderr_tail();
                if tail.is_empty() {
                    error
                } else {
                    io::Error::new(error.kind(), format!("{error}; command stderr: {tail}"))
                }
            }
            None => error,
        };
        let context = if target.profile.session_description().is_empty() {
            format!("machine '{}'", target.profile.label())
        } else if target.profile.kind() == "ssh" {
            format!(
                "machine '{}' (session {})",
                target.profile.label(),
                target.profile.session_description()
            )
        } else {
            format!(
                "machine '{}' ({} {})",
                target.profile.label(),
                target.profile.kind(),
                target.profile.target_description()
            )
        };
        io::Error::new(error.kind(), format!("{context}: {error}"))
    })
}

pub(super) fn restart_guidance() -> String {
    TARGET.with(|target| match target.borrow().as_ref() {
        Some(target) => {
            if target.profile.kind() == "ssh" {
                format!("Update Herdr and restart the server on machine '{}' (session {}). Stopping the server exits its pane processes.", target.profile.label(), target.profile.session_description())
            } else {
                format!("Update Herdr and restart the server behind {} machine '{}' ({}). Stopping the server exits its pane processes.", target.profile.kind(), target.profile.label(), target.profile.target_description())
            }
        }
        None => crate::session::active_restart_after_update_guidance(),
    })
}

pub(super) fn remote_identity() -> Option<(String, String)> {
    TARGET.with(|target| {
        target.borrow().as_ref().map(|target| {
            (
                target.profile.profile_id().to_string(),
                target.profile.session_description(),
            )
        })
    })
}

pub(super) fn socket_label() -> String {
    match remote_identity() {
        Some((id, session)) => format!("machine:{id}/{session}"),
        None => crate::api::socket_path().display().to_string(),
    }
}

pub(super) fn remote_path_is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
}

pub(super) fn caller_pane_id() -> Option<String> {
    if is_remote() {
        return None;
    }
    std::env::var("HERDR_PANE_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn parse_machine_prefix(args: &[String]) -> Result<Option<(String, Vec<String>)>, String> {
    let mut index = 1;
    let mut machine = None;
    let mut other_prefix = false;
    while let Some(arg) = args.get(index) {
        if arg == "--machine" || arg.starts_with("--machine=") {
            if machine.is_some() {
                return Err("--machine can only be specified once".into());
            }
            let value = if let Some(value) = arg.strip_prefix("--machine=") {
                value.to_owned()
            } else {
                index += 1;
                args.get(index)
                    .cloned()
                    .ok_or("missing value for --machine")?
            };
            if value.trim().is_empty() || value.starts_with('-') {
                return Err("--machine requires a saved machine label or profile ID".into());
            }
            machine = Some(value);
        } else if arg.starts_with('-') && arg != "--" {
            other_prefix = true;
            if matches!(
                arg.as_str(),
                "--session" | "--remote" | "--remote-keybindings"
            ) {
                index += 1;
            }
        } else {
            break;
        }
        index += 1;
    }
    let Some(machine) = machine else {
        return Ok(None);
    };
    if other_prefix {
        return Err("--machine cannot be combined with other launch options; it uses the saved machine's session".into());
    }
    if index >= args.len() || args[index] == "--" {
        return Err("usage: herdr --machine <label-or-id> <command>".into());
    }
    let mut cleaned = vec![args[0].clone()];
    cleaned.extend_from_slice(&args[index..]);
    Ok(Some((machine, cleaned)))
}

pub(super) fn resolve_machine(
    catalog: &EndpointCatalog,
    selector: &str,
) -> Result<ResolvedMachine, String> {
    let profiles = catalog.profiles();
    let by_id = profiles
        .iter()
        .find(|profile| profile.profile_id().as_str() == selector)
        .cloned();
    let profile = match by_id {
        Some(profile) => profile,
        None => {
            let mut matches = profiles
                .iter()
                .filter(|profile| profile.label() == selector)
                .cloned();
            let profile = matches
                .next()
                .ok_or_else(|| format!("unknown machine '{selector}'; use `herdr machine list`"))?;
            if matches.next().is_some() {
                return Err(format!(
                    "machine label '{selector}' is ambiguous; use its profile ID"
                ));
            }
            profile
        }
    };
    if !profile.enabled() {
        return Err(format!("machine '{selector}' is disabled"));
    }
    Ok(profile)
}

fn validate_machine_command(args: &[String]) -> Result<(), String> {
    let command = args.get(1).map(String::as_str).unwrap_or_default();
    let subcommand = args.get(2).map(String::as_str).unwrap_or_default();
    let supported = match command {
        "workspace" | "worktree" | "tab" | "pane" | "notification" => true,
        "agent" => {
            subcommand != "attach"
                && !(subcommand == "explain"
                    && args[3..]
                        .iter()
                        .any(|arg| arg == "--file" || arg.starts_with("--file=")))
        }
        "api" => subcommand == "snapshot",
        "status" => subcommand == "server",
        "plugin" => matches!(
            subcommand,
            "link" | "unlink" | "enable" | "disable" | "list" | "action" | "log" | "logs" | "pane"
        ),
        "server" => matches!(
            subcommand,
            "stop" | "reload-config" | "agent-manifests" | "reload-agent-manifests"
        ),
        _ => false,
    };
    if supported {
        Ok(())
    } else {
        Err(format!("`{command} {subcommand}` is not an API-backed machine command; --machine does not run local management commands or attach a TUI"))
    }
}

#[cfg(test)]
pub(super) fn with_test_client<T>(client: ApiClient, run: impl FnOnce() -> T) -> T {
    let _scope = TARGET.with(|target| {
        TargetScope(
            target.replace(Some(MachineTarget {
                profile: ResolvedMachine::Ssh(
                    SavedSshEndpoint::new("test-machine", "unused", "remote-session")
                        .expect("valid test profile"),
                ),
                bridge: None,
                client_override: Some(client),
            })),
        )
    });
    run()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).into()).collect()
    }

    #[test]
    fn machine_prefix_routes_without_consuming_command_payload() {
        for prefix in [args(&["--machine", "mac"]), args(&["--machine=mac"])] {
            let mut input = args(&["herdr"]);
            input.extend(prefix);
            input.extend(args(&["agent", "prompt", "w4:p1", "--machine"]));
            assert_eq!(
                parse_machine_prefix(&input).unwrap(),
                Some((
                    "mac".into(),
                    args(&["herdr", "agent", "prompt", "w4:p1", "--machine"])
                ))
            );
        }
        assert_eq!(
            parse_machine_prefix(&args(&[
                "herdr",
                "agent",
                "prompt",
                "w4:p1",
                "--machine=mac"
            ]))
            .unwrap(),
            None
        );
    }

    #[test]
    fn machine_prefix_rejects_missing_target_and_conflicting_global_options() {
        for input in [
            args(&["herdr", "--machine"]),
            args(&["herdr", "--machine="]),
            args(&["herdr", "--machine", "--help"]),
            args(&["herdr", "--machine", "mac"]),
            args(&[
                "herdr",
                "--machine",
                "mac",
                "--machine",
                "other",
                "agent",
                "list",
            ]),
            args(&[
                "herdr",
                "--machine",
                "mac",
                "--session",
                "other",
                "agent",
                "list",
            ]),
            args(&[
                "herdr",
                "--session",
                "other",
                "--machine",
                "mac",
                "agent",
                "list",
            ]),
            args(&[
                "herdr",
                "--remote",
                "other",
                "--machine",
                "mac",
                "agent",
                "list",
            ]),
        ] {
            assert!(parse_machine_prefix(&input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn machine_resolution_requires_a_unique_enabled_saved_machine() {
        let mac = SavedSshEndpoint::new("mac", "mac-ssh", "agents").unwrap();
        let other = SavedSshEndpoint::new("build", "builder", "default").unwrap();
        let catalog = EndpointCatalog {
            ssh: vec![mac.clone(), other],
            ..EndpointCatalog::default()
        };
        assert_eq!(
            resolve_machine(&catalog, "mac").unwrap(),
            ResolvedMachine::Ssh(mac.clone())
        );
        assert_eq!(
            resolve_machine(&catalog, mac.id.as_str()).unwrap(),
            ResolvedMachine::Ssh(mac.clone())
        );
        let shadow = SavedSshEndpoint::new(mac.id.as_str(), "shadow", "default").unwrap();
        let shadow_catalog = EndpointCatalog {
            ssh: vec![mac.clone(), shadow],
            ..EndpointCatalog::default()
        };
        assert_eq!(
            resolve_machine(&shadow_catalog, mac.id.as_str()).unwrap(),
            ResolvedMachine::Ssh(mac.clone())
        );
        assert!(resolve_machine(&catalog, "mac-ssh").is_err());
        assert!(resolve_machine(&catalog, "missing").is_err());
        let duplicate = SavedSshEndpoint::new("mac", "other", "default").unwrap();
        let duplicate_catalog = EndpointCatalog {
            ssh: vec![mac.clone(), duplicate],
            ..EndpointCatalog::default()
        };
        assert!(resolve_machine(&duplicate_catalog, "mac").is_err());
        let mut disabled = mac;
        disabled.enabled = false;
        let disabled_catalog = EndpointCatalog {
            ssh: vec![disabled],
            ..EndpointCatalog::default()
        };
        assert!(resolve_machine(&disabled_catalog, "mac").is_err());
    }

    #[test]
    fn machine_resolution_finds_socket_profiles_by_label_and_id() {
        let socket = SavedSocketEndpoint::new("muse", "/tmp/herdr-muse/herdr.sock").unwrap();
        let catalog = EndpointCatalog {
            socket: vec![socket.clone()],
            ..EndpointCatalog::default()
        };
        assert_eq!(
            resolve_machine(&catalog, "muse").unwrap(),
            ResolvedMachine::Socket(socket.clone())
        );
        assert_eq!(
            resolve_machine(&catalog, socket.id.as_str()).unwrap(),
            ResolvedMachine::Socket(socket.clone())
        );
        let mut disabled = socket;
        disabled.enabled = false;
        let disabled_catalog = EndpointCatalog {
            socket: vec![disabled],
            ..EndpointCatalog::default()
        };
        assert!(resolve_machine(&disabled_catalog, "muse").is_err());
        // A legacy catalog with the same label on both kinds is ambiguous.
        let ssh = SavedSshEndpoint::new("muse", "build", "default").unwrap();
        let socket = SavedSocketEndpoint::new("muse", "/tmp/herdr-muse/herdr.sock").unwrap();
        let ambiguous = EndpointCatalog {
            ssh: vec![ssh],
            socket: vec![socket],
            ..EndpointCatalog::default()
        };
        assert!(resolve_machine(&ambiguous, "muse").is_err());
    }

    #[test]
    fn machine_commands_reject_local_side_effects_and_tui_attach() {
        for command in [
            &["update"][..],
            &["config", "reset-keys"],
            &["machine", "remove", "mac"],
            &["session", "delete", "default"],
            &["server", "live-handoff"],
            &["agent", "attach", "w4:p1"],
            &["terminal", "attach", "w4:p1"],
            &["terminal", "session", "control", "w4:p1"],
            &["plugin", "install", "./plugin"],
            &["integration", "install", "pi"],
            &["api", "schema", "--output", "schema.json"],
            &["status", "client"],
        ] {
            let mut input = args(&["herdr"]);
            input.extend(args(command));
            assert!(validate_machine_command(&input).is_err(), "{input:?}");
        }
        for command in [
            &["agent", "list"][..],
            &["agent", "wait", "w4:p1"],
            &["pane", "split", "w4:p1", "--direction", "right"],
            &["workspace", "list"],
            &["worktree", "create", "--branch", "feature"],
            &["tab", "list"],
            &["api", "snapshot"],
            &["server", "stop"],
        ] {
            let mut input = args(&["herdr"]);
            input.extend(args(command));
            assert!(validate_machine_command(&input).is_ok(), "{input:?}");
        }
    }
}
