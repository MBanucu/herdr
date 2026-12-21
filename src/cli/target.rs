use std::cell::RefCell;
use std::io;

use crate::api::client::{ApiClient, ConnectionTarget};
use crate::client::endpoint::{EndpointCatalog, SavedSocketEndpoint};

thread_local! {
    // CLI dispatch is synchronous. Scope routing to this command, never the runtime or TUI.
    static TARGET: RefCell<Option<MachineTarget>> = const { RefCell::new(None) };
}

/// A saved socket machine resolved for one CLI command.
pub(super) type ResolvedMachine = SavedSocketEndpoint;

struct MachineTarget {
    profile: ResolvedMachine,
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
        let target = target.borrow();
        let Some(target) = target.as_ref() else {
            return Ok(ApiClient::local());
        };
        #[cfg(test)]
        if let Some(client) = &target.client_override {
            return Ok(client.clone());
        }
        Ok(ApiClient::for_target(ConnectionTarget::SocketPath(
            target.profile.path.clone(),
        )))
    })
}

pub(super) fn server_status(
    client: &ApiClient,
) -> Result<crate::api::RuntimeStatus, crate::api::client::ApiClientError> {
    if is_remote() {
        client.status_with_timeout(std::time::Duration::from_secs(15))
    } else {
        client.status()
    }
}

pub(super) fn remote_error(error: io::Error) -> io::Error {
    TARGET.with(|target| {
        let target = target.borrow();
        let Some(target) = target.as_ref() else {
            return error;
        };
        io::Error::new(
            error.kind(),
            format!(
                "machine '{}' (socket {}): {error}",
                target.profile.label,
                target.profile.path.display()
            ),
        )
    })
}

pub(super) fn restart_guidance() -> String {
    TARGET.with(|target| match target.borrow().as_ref() {
        Some(target) => format!(
            "Update Herdr and restart the server behind socket machine '{}' ({}). Stopping the server exits its pane processes.",
            target.profile.label,
            target.profile.path.display()
        ),
        None => crate::session::active_restart_after_update_guidance(),
    })
}

pub(super) fn remote_identity() -> Option<(String, String)> {
    TARGET.with(|target| {
        target.borrow().as_ref().map(|target| {
            (
                target.profile.id.as_str().to_owned(),
                target.profile.path.display().to_string(),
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
            if arg == "--session" {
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
        return Err("--machine cannot be combined with other launch options; it uses the saved machine's socket".into());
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
    resolve_machine_inner(catalog, selector, true)
}

fn resolve_machine_inner(
    catalog: &EndpointCatalog,
    selector: &str,
    require_enabled: bool,
) -> Result<ResolvedMachine, String> {
    let profile = match catalog
        .socket
        .iter()
        .find(|profile| profile.id.as_str() == selector)
    {
        Some(profile) => profile.clone(),
        None => {
            let mut matches = catalog
                .socket
                .iter()
                .filter(|profile| profile.label == selector);
            let profile = matches
                .next()
                .ok_or_else(|| format!("unknown machine '{selector}'; use `herdr machine list`"))?
                .clone();
            if matches.next().is_some() {
                return Err(format!(
                    "machine label '{selector}' is ambiguous; use its profile ID"
                ));
            }
            profile
        }
    };
    if require_enabled && !profile.enabled {
        return Err(format!("machine '{selector}' is disabled"));
    }
    Ok(profile)
}

/// Resolves a machine for catalog management, where disabled machines are
/// valid targets (enable/remove/rename/status).
pub(super) fn resolve_machine_any(
    catalog: &EndpointCatalog,
    selector: &str,
) -> Result<ResolvedMachine, String> {
    // Management commands (status, rename, enable, disable, remove) work on
    // disabled machines too, and must see the real enabled state.
    resolve_machine_inner(catalog, selector, false)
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
                profile: SavedSocketEndpoint::new(
                    "test-machine",
                    "/tmp/herdr-test-machine/herdr.sock",
                    None,
                )
                .expect("valid test profile"),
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
        ] {
            assert!(parse_machine_prefix(&input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn machine_resolution_requires_a_unique_enabled_saved_machine() {
        let mac = SavedSocketEndpoint::new("mac", "/tmp/herdr-mac/herdr.sock", None).unwrap();
        let other = SavedSocketEndpoint::new("build", "/tmp/herdr-build/herdr.sock", None).unwrap();
        let catalog = EndpointCatalog {
            socket: vec![mac.clone(), other],
            ..EndpointCatalog::default()
        };
        assert_eq!(resolve_machine(&catalog, "mac").unwrap(), mac);
        assert_eq!(resolve_machine(&catalog, mac.id.as_str()).unwrap(), mac);
        let shadow =
            SavedSocketEndpoint::new(mac.id.as_str(), "/tmp/herdr-shadow/herdr.sock", None)
                .unwrap();
        let shadow_catalog = EndpointCatalog {
            socket: vec![mac.clone(), shadow],
            ..EndpointCatalog::default()
        };
        assert_eq!(
            resolve_machine(&shadow_catalog, mac.id.as_str()).unwrap(),
            mac
        );
        assert!(resolve_machine(&catalog, "/tmp/herdr-mac/herdr.sock").is_err());
        assert!(resolve_machine(&catalog, "missing").is_err());
        let duplicate =
            SavedSocketEndpoint::new("mac", "/tmp/herdr-other/herdr.sock", None).unwrap();
        let duplicate_catalog = EndpointCatalog {
            socket: vec![mac.clone(), duplicate],
            ..EndpointCatalog::default()
        };
        assert!(resolve_machine(&duplicate_catalog, "mac").is_err());
        let mut disabled = mac;
        disabled.enabled = false;
        let disabled_catalog = EndpointCatalog {
            socket: vec![disabled],
            ..EndpointCatalog::default()
        };
        assert!(resolve_machine(&disabled_catalog, "mac").is_err());
        assert!(resolve_machine_any(&disabled_catalog, "mac").is_ok());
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
