//! Contract hooks between the socket-only core and the plugin that owns a
//! machine's transport.
//!
//! A plugin that registers socket machines may declare two well-known
//! actions in its manifest (`herdr-plugin.toml`):
//!
//! ```toml
//! [[actions]]
//! id = "machine-health"
//! title = "Report machine health"
//! command = ["./bin/health"]
//!
//! [[actions]]
//! id = "machine-teardown"
//! title = "Tear down machine transport"
//! command = ["./bin/teardown"]
//! ```
//!
//! The core invokes `machine-health` when an owned socket machine is
//! unreachable (at most once per minute per machine from the client
//! supervisor, and on demand from `herdr machine status`) and surfaces the
//! first non-empty stdout line in machine status and diagnostics. It invokes
//! `machine-teardown` when an owned machine is disabled or removed; the
//! disable/remove always succeeds even if the plugin is missing or fails.
//!
//! Hook processes run with the plugin root as working directory, no stdin,
//! captured stdout/stderr, and these environment variables in addition to
//! the usual plugin variables (`HERDR_PLUGIN_ID`, `HERDR_PLUGIN_ROOT`,
//! `HERDR_PLUGIN_CONFIG_DIR`, `HERDR_PLUGIN_STATE_DIR`,
//! `HERDR_PLUGIN_ACTION_ID`, `HERDR_BIN_PATH`, `HERDR_ENV=1`):
//!
//! - `HERDR_MACHINE_HOOK`: `health` or `teardown`
//! - `HERDR_MACHINE_HOOK_REASON`: `unreachable`, `disable`, or `remove`
//! - `HERDR_MACHINE_ID`, `HERDR_MACHINE_LABEL`
//! - `HERDR_MACHINE_SOCKET_PATH`: stored API socket path
//! - `HERDR_MACHINE_CLIENT_SOCKET_PATH`: derived client socket path
//! - `HERDR_MACHINE_ERROR`: connection error text (health hook only)
//!
//! Timeouts: health 5 seconds, teardown 10 seconds. A hook that times out
//! is killed. Health answers are truncated to one line of 200 characters.

use std::io::Read as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::SavedSocketEndpoint;

pub(crate) const HEALTH_ACTION_ID: &str = "machine-health";
pub(crate) const TEARDOWN_ACTION_ID: &str = "machine-teardown";
pub(crate) const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER_CHARS: usize = 200;
const MAX_OUTPUT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MachineHook {
    Health,
    Teardown,
}

impl MachineHook {
    fn action_id(self) -> &'static str {
        match self {
            Self::Health => HEALTH_ACTION_ID,
            Self::Teardown => TEARDOWN_ACTION_ID,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Health => "health",
            Self::Teardown => "teardown",
        }
    }

    fn timeout(self) -> Duration {
        match self {
            Self::Health => HEALTH_TIMEOUT,
            Self::Teardown => TEARDOWN_TIMEOUT,
        }
    }
}

/// Invokes the owning plugin's hook action for `profile`.
///
/// Returns `Ok(Some(answer))` with the hook's first stdout line,
/// `Ok(None)` when the machine has no owner or the owner declares no such
/// action, and `Err(message)` when the plugin is missing, disabled, or the
/// hook fails or times out. Callers must treat every outcome as advisory:
/// health answers only annotate status, and teardown never blocks
/// disable/remove.
pub(crate) fn invoke_machine_hook(
    profile: &SavedSocketEndpoint,
    hook: MachineHook,
    reason: &str,
    error: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(plugin_id) = profile.plugin.as_deref() else {
        return Ok(None);
    };
    let plugins = crate::persist::plugin_registry::load();
    invoke_machine_hook_with_registry(profile, hook, reason, error, &plugins, plugin_id)
}

fn invoke_machine_hook_with_registry(
    profile: &SavedSocketEndpoint,
    hook: MachineHook,
    reason: &str,
    error: Option<&str>,
    plugins: &[crate::api::schema::InstalledPluginInfo],
    plugin_id: &str,
) -> Result<Option<String>, String> {
    let Some(plugin) = plugins.iter().find(|plugin| plugin.plugin_id == plugin_id) else {
        return Err(format!(
            "owning plugin '{plugin_id}' is not installed; its {} hook cannot run",
            hook.name()
        ));
    };
    if !plugin.enabled {
        return Err(format!(
            "owning plugin '{plugin_id}' is disabled; its {} hook cannot run",
            hook.name()
        ));
    }
    let Some(action) = plugin
        .actions
        .iter()
        .find(|action| action.id == hook.action_id())
    else {
        return Ok(None);
    };
    let Some((program, args)) = action.command.split_first() else {
        return Err(format!(
            "plugin '{plugin_id}' action '{}' has an empty command",
            hook.action_id()
        ));
    };
    let _ = crate::plugin_paths::ensure_plugin_user_dirs(plugin_id);
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(&plugin.plugin_root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("HERDR_ENV", "1")
        .env("HERDR_PLUGIN_ID", plugin_id)
        .env("HERDR_PLUGIN_ROOT", &plugin.plugin_root)
        .env(
            "HERDR_PLUGIN_CONFIG_DIR",
            crate::plugin_paths::plugin_config_dir(plugin_id),
        )
        .env(
            "HERDR_PLUGIN_STATE_DIR",
            crate::plugin_paths::plugin_state_dir(plugin_id),
        )
        .env("HERDR_PLUGIN_ACTION_ID", hook.action_id())
        .env("HERDR_MACHINE_HOOK", hook.name())
        .env("HERDR_MACHINE_HOOK_REASON", reason)
        .env("HERDR_MACHINE_ID", profile.id.as_str())
        .env("HERDR_MACHINE_LABEL", &profile.label)
        .env("HERDR_MACHINE_SOCKET_PATH", &profile.path)
        .env(
            "HERDR_MACHINE_CLIENT_SOCKET_PATH",
            profile.client_socket_path(),
        );
    if let Some(error) = error {
        command.env("HERDR_MACHINE_ERROR", error);
    }
    if let Ok(current_exe) = crate::platform::launch_executable() {
        command.env("HERDR_BIN_PATH", current_exe);
    }
    let mut child = command.spawn().map_err(|spawn_error| {
        format!(
            "failed to run plugin '{plugin_id}' {} hook: {spawn_error}",
            hook.name()
        )
    })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || read_capped(stdout));
    let stderr_reader = std::thread::spawn(move || read_capped(stderr));
    let deadline = Instant::now() + hook.timeout();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_reader.join();
                    let _ = stderr_reader.join();
                    return Err(format!(
                        "plugin '{plugin_id}' {} hook timed out after {}s",
                        hook.name(),
                        hook.timeout().as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(wait_error) => {
                return Err(format!(
                    "failed waiting for plugin '{plugin_id}' {} hook: {wait_error}",
                    hook.name()
                ));
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    if status.success() {
        Ok(first_line(&stdout))
    } else {
        let detail = first_line(&stderr)
            .or_else(|| first_line(&stdout))
            .unwrap_or_else(|| format!("exited with {status}"));
        Err(format!(
            "plugin '{plugin_id}' {} hook failed: {detail}",
            hook.name()
        ))
    }
}

fn read_capped(stream: Option<impl std::io::Read>) -> String {
    let Some(stream) = stream else {
        return String::new();
    };
    let mut buffer = Vec::new();
    let _ = stream
        .take(MAX_OUTPUT_BYTES as u64)
        .read_to_end(&mut buffer);
    String::from_utf8_lossy(&buffer).into_owned()
}

fn first_line(output: &str) -> Option<String> {
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(MAX_ANSWER_CHARS).collect())
}

/// Convenience wrapper for disable/remove paths: logs and swallows every
/// failure so the catalog change always proceeds.
pub(crate) fn notify_machine_teardown(profile: &SavedSocketEndpoint, reason: &str) {
    match invoke_machine_hook(profile, MachineHook::Teardown, reason, None) {
        Ok(_) => {}
        Err(message) => {
            tracing::warn!(machine = %profile.label, %message, "machine teardown hook did not run");
            eprintln!("warning: {message}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{InstalledPluginInfo, PluginManifestAction, PluginSourceInfo};

    fn fake_plugin(root: &std::path::Path, script: &str) -> InstalledPluginInfo {
        std::fs::create_dir_all(root).unwrap();
        let script_path = root.join("hook.sh");
        std::fs::write(&script_path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let action = |id: &str| PluginManifestAction {
            id: id.into(),
            title: id.into(),
            description: None,
            contexts: Vec::new(),
            platforms: None,
            command: vec![script_path.display().to_string()],
        };
        InstalledPluginInfo {
            plugin_id: "example.fake".into(),
            name: "Fake".into(),
            version: "0.1.0".into(),
            min_herdr_version: String::new(),
            description: None,
            manifest_path: root.join("herdr-plugin.toml").display().to_string(),
            plugin_root: root.display().to_string(),
            enabled: true,
            platforms: None,
            build: Vec::new(),
            startup: Vec::new(),
            actions: vec![action(HEALTH_ACTION_ID), action(TEARDOWN_ACTION_ID)],
            events: Vec::new(),
            panes: Vec::new(),
            link_handlers: Vec::new(),
            source: PluginSourceInfo::default(),
            warnings: Vec::new(),
        }
    }

    fn profile() -> SavedSocketEndpoint {
        SavedSocketEndpoint::new(
            "nixos",
            "/tmp/herdr-nixos/herdr.sock",
            Some("example.fake".into()),
        )
        .unwrap()
    }

    #[test]
    fn health_hook_answer_and_environment_reach_the_plugin() {
        let root = std::env::temp_dir().join(format!("herdr-hook-health-{}", std::process::id()));
        let plugin = fake_plugin(
            &root,
            "#!/bin/sh\necho \"peer offline ($HERDR_MACHINE_HOOK/$HERDR_MACHINE_HOOK_REASON $HERDR_MACHINE_LABEL $HERDR_MACHINE_SOCKET_PATH)\"\n",
        );
        let answer = invoke_machine_hook_with_registry(
            &profile(),
            MachineHook::Health,
            "unreachable",
            Some("connection refused"),
            &[plugin],
            "example.fake",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            answer,
            "peer offline (health/unreachable nixos /tmp/herdr-nixos/herdr.sock)"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn teardown_hook_runs_and_missing_plugin_is_an_advisory_error() {
        let root = std::env::temp_dir().join(format!("herdr-hook-teardown-{}", std::process::id()));
        let marker = root.join("torn-down");
        let plugin = fake_plugin(
            &root,
            &format!(
                "#!/bin/sh\necho \"$HERDR_MACHINE_HOOK_REASON\" > {}\n",
                marker.display()
            ),
        );
        invoke_machine_hook_with_registry(
            &profile(),
            MachineHook::Teardown,
            "remove",
            None,
            &[plugin],
            "example.fake",
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "remove");

        let error = invoke_machine_hook_with_registry(
            &profile(),
            MachineHook::Teardown,
            "remove",
            None,
            &[],
            "example.fake",
        )
        .unwrap_err();
        assert!(error.contains("not installed"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn failing_hook_reports_first_stderr_line() {
        let root = std::env::temp_dir().join(format!("herdr-hook-fail-{}", std::process::id()));
        let plugin = fake_plugin(&root, "#!/bin/sh\necho 'credential expired' >&2\nexit 3\n");
        let error = invoke_machine_hook_with_registry(
            &profile(),
            MachineHook::Health,
            "unreachable",
            None,
            &[plugin],
            "example.fake",
        )
        .unwrap_err();
        assert!(error.contains("credential expired"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unowned_machine_has_no_hook() {
        let profile =
            SavedSocketEndpoint::new("plain", "/tmp/herdr-plain/herdr.sock", None).unwrap();
        assert_eq!(
            invoke_machine_hook(&profile, MachineHook::Health, "unreachable", None).unwrap(),
            None
        );
    }
}
