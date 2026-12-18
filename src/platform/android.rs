//! Android/Termux platform policy for the shared Unix and Linux-family code.
//!
//! Compiled only for `target_os = "android"`. Core modules consume the values
//! through the platform boundary and never branch on the Android target.
//! Process and session inspection come from the shared Linux-family procfs
//! implementation; this module owns only the Termux-specific policy overrides.

use super::{AppPathPolicy, CapabilitySupport, HostPowerEvent, HostShutdownIntentCell};

pub(super) const DEFAULT_PANE_SHELL: &str = "/data/data/com.termux/files/usr/bin/sh";
pub(super) const COMMAND_SHELL: &str = "/data/data/com.termux/files/usr/bin/sh";

pub(super) const SYSTEM_SSH_CONFIG: Option<&str> =
    Some("/data/data/com.termux/files/usr/etc/ssh/ssh_config");
// Termux's private prefix leaves too little room for OpenSSH's %C expansion
// plus its atomic staging suffix in a Unix socket path.
pub(super) const SSH_MULTIPLEXING: bool = false;
// Android has no generally writable /tmp.
pub(super) const SSH_TMP_FALLBACK: bool = false;
pub(super) const REMOTE_BRIDGE_TMP_FALLBACK: bool = false;

// Shared Unix path resolution uses Termux HOME and honors XDG overrides.
pub(super) const APP_PATHS: AppPathPolicy = AppPathPolicy {
    honors_xdg_env: true,
    home_fallback: true,
};

// Same-UID procfs facts are required for agent/foreground detection, but may
// be restricted. Callers must degrade without panic or mis-attribution.
pub(super) const PROCESS_INSPECTION: CapabilitySupport = CapabilitySupport::BestEffort;
// /proc/<pid>/fd and environ/cmdline are best-effort; consumers must cope
// when open descriptors are empty or unreadable.
pub(super) const PROCESS_OPEN_FILE_INSPECTION: CapabilitySupport = CapabilitySupport::BestEffort;
// Shared Unix PTY behavior is supported on Termux.
pub(super) const PTY: CapabilitySupport = CapabilitySupport::Supported;
// Android has no logind/systemd or launchd host service monitors.
pub(super) const HOST_POWER_MONITOR: CapabilitySupport = CapabilitySupport::Disabled;
pub(super) const HOST_SHUTDOWN_MONITOR: CapabilitySupport = CapabilitySupport::Disabled;
// The Android target never needs WSL runtime marker probing.
pub(super) const WSL_DETECTION: bool = false;

pub(super) const IN_APP_SELF_UPDATE: CapabilitySupport = CapabilitySupport::Disabled;
pub(super) const SELF_UPDATE_DISABLED_MESSAGE: Option<&str> = Some(
    "self-update is disabled for Android/Termux builds; update with the install script or package manager",
);
pub(super) const BACKGROUND_UPDATE_CHECKS: bool = false;

pub(super) fn monitor_host_power(
    _sender: tokio::sync::mpsc::UnboundedSender<HostPowerEvent>,
) -> Option<tokio::task::JoinHandle<()>> {
    None
}

pub(super) fn monitor_host_shutdown(
    _requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _intent: HostShutdownIntentCell,
    _wake: impl Fn() + Send + Sync + 'static,
) -> Option<tokio::task::JoinHandle<()>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn termux_policy_uses_the_termux_prefix_and_disables_host_services() {
        assert_eq!(DEFAULT_PANE_SHELL, COMMAND_SHELL);
        assert!(DEFAULT_PANE_SHELL.starts_with("/data/data/com.termux/files/usr/"));
        assert!(SYSTEM_SSH_CONFIG
            .is_some_and(|path| path.starts_with("/data/data/com.termux/files/usr/")));
        assert!(!SSH_MULTIPLEXING);
        assert!(!SSH_TMP_FALLBACK);
        assert!(!REMOTE_BRIDGE_TMP_FALLBACK);
        assert!(SELF_UPDATE_DISABLED_MESSAGE.is_some());
        assert!(!BACKGROUND_UPDATE_CHECKS);
    }

    #[test]
    fn termux_capabilities_cover_supported_best_effort_and_disabled_outcomes() {
        assert!(APP_PATHS.honors_xdg_env);
        assert!(APP_PATHS.home_fallback);
        assert_eq!(PROCESS_INSPECTION, CapabilitySupport::BestEffort);
        assert_eq!(PROCESS_OPEN_FILE_INSPECTION, CapabilitySupport::BestEffort);
        assert_eq!(PTY, CapabilitySupport::Supported);
        assert_eq!(HOST_POWER_MONITOR, CapabilitySupport::Disabled);
        assert_eq!(HOST_SHUTDOWN_MONITOR, CapabilitySupport::Disabled);
        assert!(!WSL_DETECTION);
        assert_eq!(IN_APP_SELF_UPDATE, CapabilitySupport::Disabled);
        assert!(SELF_UPDATE_DISABLED_MESSAGE
            .is_some_and(|message| message.starts_with("self-update is disabled")));
    }

    #[test]
    fn termux_self_update_fails_before_any_channel_or_network_work() {
        let error = crate::update::self_update(crate::update::SelfUpdateOptions::default())
            .expect_err("Termux self-update must be disabled");
        assert_eq!(error, SELF_UPDATE_DISABLED_MESSAGE.unwrap());
        assert_eq!(
            crate::platform::self_update_capability(),
            CapabilitySupport::Disabled
        );
        assert_eq!(
            crate::platform::background_update_capability(),
            CapabilitySupport::Disabled
        );
    }
}
