//! Platform-specific process and filesystem operations.
//!
//! Centralizes OS-dependent behavior behind a clean boundary so core
//! modules don't scatter `#[cfg]` branches through product logic.

#[cfg(target_os = "android")]
mod android;

/// Availability of an Android-sensitive platform capability.
///
/// `BestEffort` callers must tolerate empty or missing facts without treating
/// them as an error. `Disabled` callers must skip the operation entirely and
/// use a documented fallback instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CapabilitySupport {
    Supported,
    // Constructed by the Android provider; non-Android providers only use
    // Supported/Disabled.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    BestEffort,
    Disabled,
}

impl CapabilitySupport {
    pub(crate) const fn available(self) -> bool {
        !matches!(self, Self::Disabled)
    }
}

/// App config/state path resolution policy supplied by the platform provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AppPathPolicy {
    pub(crate) honors_xdg_env: bool,
    pub(crate) home_fallback: bool,
}

/// Fallback used when neither config nor SHELL selects an interactive shell.
#[cfg(not(windows))]
pub(crate) const DEFAULT_PANE_SHELL: &str = {
    #[cfg(target_os = "android")]
    {
        android::DEFAULT_PANE_SHELL
    }
    #[cfg(not(target_os = "android"))]
    {
        "/bin/sh"
    }
};

/// Shell used for detached custom commands, custom-command PTYs, and the
/// scrollback editor on the shared Unix/Linux-family implementations.
#[cfg(not(windows))]
pub(crate) const fn command_shell() -> &'static str {
    #[cfg(target_os = "android")]
    {
        android::COMMAND_SHELL
    }
    #[cfg(not(target_os = "android"))]
    {
        "/bin/sh"
    }
}

/// System OpenSSH configuration path for shared Unix transport policy.
#[cfg(unix)]
pub(crate) const fn remote_ssh_config_system_path() -> Option<&'static str> {
    #[cfg(target_os = "android")]
    {
        android::SYSTEM_SSH_CONFIG
    }
    #[cfg(not(target_os = "android"))]
    {
        Some("/etc/ssh/ssh_config")
    }
}

/// Whether OpenSSH control-socket multiplexing fits the platform path limits.
#[cfg(unix)]
pub(crate) const fn remote_ssh_multiplexing_enabled() -> bool {
    #[cfg(target_os = "android")]
    {
        android::SSH_MULTIPLEXING
    }
    #[cfg(not(target_os = "android"))]
    {
        true
    }
}

/// Whether SSH private config directories may fall back to `/tmp`.
#[cfg(unix)]
pub(crate) const fn remote_ssh_tmp_fallback_enabled() -> bool {
    #[cfg(target_os = "android")]
    {
        android::SSH_TMP_FALLBACK
    }
    #[cfg(not(target_os = "android"))]
    {
        true
    }
}

/// Whether a remote bridge socket may fall back to `/tmp` when the private
/// temporary directory is too long for a Unix socket path.
#[cfg(unix)]
pub(crate) const fn remote_bridge_tmp_fallback_enabled() -> bool {
    #[cfg(target_os = "android")]
    {
        android::REMOTE_BRIDGE_TMP_FALLBACK
    }
    #[cfg(not(target_os = "android"))]
    {
        true
    }
}

/// Explicit message when in-app self-update is disabled on this platform.
pub(crate) const fn self_update_disabled_message() -> Option<&'static str> {
    #[cfg(target_os = "android")]
    {
        android::SELF_UPDATE_DISABLED_MESSAGE
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// Whether startup background update checks are enabled on this platform.
pub(crate) const fn background_update_checks_enabled() -> bool {
    #[cfg(target_os = "android")]
    {
        android::BACKGROUND_UPDATE_CHECKS
    }
    #[cfg(not(target_os = "android"))]
    {
        true
    }
}

/// Config and state directory path resolution policy for shared callers.
pub(crate) const fn app_path_policy() -> AppPathPolicy {
    #[cfg(target_os = "android")]
    {
        android::APP_PATHS
    }
    #[cfg(not(target_os = "android"))]
    {
        AppPathPolicy {
            honors_xdg_env: true,
            home_fallback: true,
        }
    }
}

/// Process/foreground/session inspection availability for shared callers.
pub(crate) const fn process_inspection_capability() -> CapabilitySupport {
    #[cfg(target_os = "android")]
    {
        android::PROCESS_INSPECTION
    }
    #[cfg(not(target_os = "android"))]
    {
        if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            CapabilitySupport::Supported
        } else {
            CapabilitySupport::Disabled
        }
    }
}

/// Process open-file descriptor inspection availability for shared callers.
pub(crate) const fn process_open_file_inspection_capability() -> CapabilitySupport {
    #[cfg(target_os = "android")]
    {
        android::PROCESS_OPEN_FILE_INSPECTION
    }
    #[cfg(not(target_os = "android"))]
    {
        if cfg!(target_os = "linux") {
            CapabilitySupport::Supported
        } else {
            CapabilitySupport::Disabled
        }
    }
}

/// Interactive PTY launch availability for shared callers.
pub(crate) const fn pty_capability() -> CapabilitySupport {
    #[cfg(target_os = "android")]
    {
        android::PTY
    }
    #[cfg(not(target_os = "android"))]
    {
        if cfg!(any(unix, windows)) {
            CapabilitySupport::Supported
        } else {
            CapabilitySupport::Disabled
        }
    }
}

/// Host power monitor availability for shared callers.
pub(crate) const fn host_power_monitor_capability() -> CapabilitySupport {
    #[cfg(target_os = "android")]
    {
        android::HOST_POWER_MONITOR
    }
    #[cfg(not(target_os = "android"))]
    {
        if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            CapabilitySupport::Supported
        } else {
            CapabilitySupport::Disabled
        }
    }
}

/// Host shutdown monitor availability for shared callers.
pub(crate) const fn host_shutdown_monitor_capability() -> CapabilitySupport {
    #[cfg(target_os = "android")]
    {
        android::HOST_SHUTDOWN_MONITOR
    }
    #[cfg(not(target_os = "android"))]
    {
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            CapabilitySupport::Supported
        } else {
            CapabilitySupport::Disabled
        }
    }
}

/// Whether runtime WSL marker probing is meaningful on this target.
pub(crate) const fn wsl_detection_enabled() -> bool {
    #[cfg(target_os = "android")]
    {
        android::WSL_DETECTION
    }
    #[cfg(not(target_os = "android"))]
    {
        true
    }
}

pub(crate) const fn self_update_capability() -> CapabilitySupport {
    #[cfg(target_os = "android")]
    {
        android::IN_APP_SELF_UPDATE
    }
    #[cfg(not(target_os = "android"))]
    {
        CapabilitySupport::Supported
    }
}

pub(crate) const fn background_update_capability() -> CapabilitySupport {
    if background_update_checks_enabled() {
        CapabilitySupport::Supported
    } else {
        CapabilitySupport::Disabled
    }
}

#[cfg(unix)]
pub(crate) mod ssh_agent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Native adapters construct only the event classifications their OS can report.
#[allow(dead_code)]
pub(crate) enum HostPowerEvent {
    Suspend,
    AutomaticResume,
    InteractiveResume,
    UnclassifiedResume,
}

pub(crate) struct HostPowerMonitor {
    events: tokio::sync::mpsc::UnboundedReceiver<HostPowerEvent>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl HostPowerMonitor {
    pub(crate) fn start(enabled: bool) -> Self {
        let (sender, events) = tokio::sync::mpsc::unbounded_channel();
        let task = if enabled && host_power_monitor_capability().available() {
            monitor_host_power(sender)
        } else {
            None
        };
        Self { events, task }
    }

    pub(crate) fn try_recv(&mut self) -> Option<HostPowerEvent> {
        self.events.try_recv().ok()
    }

    pub(crate) async fn recv(&mut self) -> HostPowerEvent {
        match self.events.recv().await {
            Some(event) => event,
            None => std::future::pending().await,
        }
    }
}

impl Drop for HostPowerMonitor {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(target_os = "android")]
use android::{monitor_host_power, monitor_host_shutdown};

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
fn monitor_host_power(
    _sender: tokio::sync::mpsc::UnboundedSender<HostPowerEvent>,
) -> Option<tokio::task::JoinHandle<()>> {
    None
}

pub(crate) struct HostShutdownMonitor {
    task: Option<tokio::task::JoinHandle<()>>,
}

impl HostShutdownMonitor {
    pub(crate) fn start(
        requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
        intent: HostShutdownIntentCell,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let task = host_shutdown_monitor_capability()
            .available()
            .then(|| monitor_host_shutdown(requested, intent, wake))
            .flatten();
        Self { task }
    }
}

impl Drop for HostShutdownMonitor {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// A restart or shutdown the host announced but has not committed to yet.
///
/// Live handoff carries it so a replacement server still recognizes the
/// commit point. The value is captured when the old server builds its handoff
/// manifest; announcements or cancellations that arrive after that and before
/// the replacement starts its monitor reach only the old server. Each handoff
/// phase may take up to 30 seconds, so that window can last tens of seconds.
/// Only macOS reports an intent; the timestamp is in its boot-wide monotonic
/// clock, which is shared by the old and new server processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HostShutdownIntent {
    announced_at_ns: u64,
}

/// The pending host shutdown intent shared by the server and its monitor.
// Windows has no live handoff and no announcement to record, so nothing reads it there.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Debug, Clone, Default)]
pub(crate) struct HostShutdownIntentCell(
    std::sync::Arc<std::sync::Mutex<Option<HostShutdownIntent>>>,
);

// Windows has no live handoff and no announcement to record, so nothing reads it there.
#[cfg_attr(windows, allow(dead_code))]
impl HostShutdownIntentCell {
    pub(crate) fn get(&self) -> Option<HostShutdownIntent> {
        *self.lock()
    }

    pub(crate) fn set(&self, intent: Option<HostShutdownIntent>) {
        *self.lock() = intent;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<HostShutdownIntent>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
fn monitor_host_shutdown(
    _requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _intent: HostShutdownIntentCell,
    _wake: impl Fn() + Send + Sync + 'static,
) -> Option<tokio::task::JoinHandle<()>> {
    None
}

#[cfg(not(windows))]
pub(crate) fn host_shutdown_in_progress() -> bool {
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundProcess {
    pub pid: u32,
    pub name: String,
    pub argv0: Option<String>,
    pub argv: Option<Vec<String>>,
    pub cmdline: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundJob {
    pub process_group_id: u32,
    pub processes: Vec<ForegroundProcess>,
}

/// A request from outside the process to stop the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerQuitSignal {
    #[cfg(unix)]
    Interrupt,
    #[cfg(unix)]
    Terminate,
    #[cfg(not(unix))]
    ConsoleControl,
}

impl std::fmt::Display for ServerQuitSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            #[cfg(unix)]
            Self::Interrupt => "SIGINT",
            #[cfg(unix)]
            Self::Terminate => "SIGTERM",
            #[cfg(not(unix))]
            Self::ConsoleControl => "console control event",
        })
    }
}

#[cfg(not(unix))]
pub(crate) fn spawn_server_signal_monitor(
    on_quit: impl Fn(ServerQuitSignal) + Send + Sync + 'static,
) {
    if let Err(err) = ctrlc::set_handler(move || on_quit(ServerQuitSignal::ConsoleControl)) {
        tracing::warn!(%err, "failed to install server stop handler");
    }
}

#[cfg(not(unix))]
pub(crate) fn ignore_server_hangup() {}

#[cfg(not(unix))]
pub(crate) fn local_stream_peer_description(_stream: &crate::ipc::LocalStream) -> Option<String> {
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Hangup,
    Terminate,
    Kill,
}

/// Why a pane runtime ended, before application persistence policy is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildExitReason {
    Exited,
    Interrupted,
    /// Imported runtimes have no child wait handle in the replacement server.
    #[cfg(unix)]
    Handoff,
    WaitFailed,
}

impl ChildExitReason {
    pub(crate) fn requires_session_checkpoint(self) -> bool {
        match self {
            Self::Interrupted => true,
            #[cfg(unix)]
            Self::Handoff => true,
            _ => false,
        }
    }
}

#[cfg(unix)]
pub(crate) use unix_common::{
    classify_child_exit, lock_file_exclusive, lock_file_shared, poll_fd_readable, read_fd,
    shared_ssh_control_path, try_lock_file_exclusive, unlock_file,
};
#[cfg(not(unix))]
pub(crate) fn lock_file_exclusive(file: &std::fs::File) -> std::io::Result<()> {
    file.lock()
}
#[cfg(not(unix))]
pub(crate) fn lock_file_shared(file: &std::fs::File) -> std::io::Result<()> {
    file.lock_shared()
}
#[cfg(not(unix))]
pub(crate) fn unlock_file(file: &std::fs::File) -> std::io::Result<()> {
    file.unlock()
}
#[cfg(not(unix))]
pub(crate) fn try_lock_file_exclusive(file: &std::fs::File) -> std::io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(err)) => Err(err),
    }
}

// Tests inject their own probe because the recorded hangup is process-global.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn server_hangup_is_recent() -> bool {
    #[cfg(unix)]
    {
        unix_common::server_hangup_is_recent()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn classify_child_exit(_status: &portable_pty::ExitStatus) -> ChildExitReason {
    ChildExitReason::Exited
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(crate) fn launch_executable() -> std::io::Result<std::path::PathBuf> {
    std::env::current_exe()
}

pub(crate) fn detached_custom_command_process(command: &str) -> std::process::Command {
    let mut process = detached_custom_command_process_platform(command);
    configure_background_command(&mut process);
    process
}

pub(crate) fn pane_custom_command_pty_builder(command: &str) -> portable_pty::CommandBuilder {
    pane_custom_command_pty_builder_platform(command)
}

pub(crate) fn apply_pane_runtime_marker(command: &mut portable_pty::CommandBuilder) {
    apply_pane_runtime_marker_platform(command);
}

pub(crate) fn prepare_paste_text_for_pty(text: String) -> String {
    prepare_paste_text_for_pty_platform(text)
}

pub(crate) fn plugin_runtime_path(path: &std::path::Path) -> std::path::PathBuf {
    plugin_runtime_path_platform(path)
}

pub(crate) fn normalize_cwd_for_launch(path: &std::path::Path) -> std::path::PathBuf {
    normalize_cwd_for_launch_platform(path)
}

#[cfg(not(windows))]
fn normalize_cwd_for_launch_platform(path: &std::path::Path) -> std::path::PathBuf {
    path.to_path_buf()
}

#[cfg(not(windows))]
fn plugin_runtime_path_platform(path: &std::path::Path) -> std::path::PathBuf {
    path.to_path_buf()
}

#[cfg(not(windows))]
fn prepare_paste_text_for_pty_platform(text: String) -> String {
    text
}

#[cfg(not(windows))]
pub(crate) fn terminal_title_for_presentation(title: &str) -> &str {
    title
}

#[cfg(not(windows))]
fn apply_pane_runtime_marker_platform(_command: &mut portable_pty::CommandBuilder) {}

pub(crate) fn configure_background_command(command: &mut std::process::Command) {
    configure_background_command_platform(command);
}

#[cfg(not(windows))]
fn configure_background_command_platform(_command: &mut std::process::Command) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlatformCapabilities {
    pub(crate) live_handoff: bool,
    pub(crate) direct_terminal_attach: bool,
    pub(crate) preserve_legacy_doubled_escape_input: bool,
    pub(crate) process_inspection: CapabilitySupport,
    pub(crate) process_open_file_inspection: CapabilitySupport,
    pub(crate) pty: CapabilitySupport,
    pub(crate) app_paths: AppPathPolicy,
    pub(crate) in_app_self_update: CapabilitySupport,
    pub(crate) background_update_checks: CapabilitySupport,
}

pub(crate) const fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        live_handoff: cfg!(unix),
        direct_terminal_attach: cfg!(unix),
        preserve_legacy_doubled_escape_input: cfg!(target_os = "macos"),
        process_inspection: process_inspection_capability(),
        process_open_file_inspection: process_open_file_inspection_capability(),
        pty: pty_capability(),
        app_paths: app_path_policy(),
        in_app_self_update: self_update_capability(),
        background_update_checks: background_update_capability(),
    }
}

/// Reject PTY launch before terminal or process setup when the platform has no
/// PTY capability, so callers report an unsupported platform instead of a
/// partial launch failure.
pub(crate) fn ensure_pty_supported() -> std::io::Result<()> {
    ensure_capability_supported(capabilities().pty, "PTY panes")
}

fn ensure_capability_supported(
    support: CapabilitySupport,
    feature: &'static str,
) -> std::io::Result<()> {
    if support.available() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!("{feature} are not supported on this platform"),
        ))
    }
}

/// The byte the host terminal sends for Backspace according to the tty's erase
/// setting (e.g. `^H` for MobaXterm and PuTTY-style terminals), when known.
pub(crate) fn terminal_erase_byte() -> Option<u8> {
    #[cfg(unix)]
    return unix_common::terminal_erase_byte();
    #[cfg(not(unix))]
    None
}

/// Error kind marker for a terminal that momentarily has no usable grid.
///
/// A window drag can sample a zero-sized grid before the terminal settles, so
/// this is distinct from a real terminal failure. Startup still rejects it; the
/// resize watcher treats it as a transient sample instead of a dead terminal.
#[derive(Debug)]
pub(crate) struct ZeroSizedGridError;

impl std::fmt::Display for ZeroSizedGridError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("terminal reported a zero-sized grid")
    }
}

impl std::error::Error for ZeroSizedGridError {}

pub(crate) fn zero_sized_terminal_grid_error() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, ZeroSizedGridError)
}

/// Whether an error only means the terminal has no usable size yet, so a
/// resizing terminal should keep its last known geometry instead of detaching.
pub(crate) fn is_transient_terminal_grid_error(err: &std::io::Error) -> bool {
    err.get_ref()
        .is_some_and(|inner| inner.is::<ZeroSizedGridError>())
}

pub(crate) fn terminal_grid_size() -> std::io::Result<(u16, u16)> {
    #[cfg(unix)]
    let (cols, rows) = unix_common::read_terminal_grid_size()?;
    #[cfg(windows)]
    let (cols, rows) = windows::read_terminal_grid_size()?;
    #[cfg(not(any(unix, windows)))]
    let (cols, rows) = fallback::read_terminal_grid_size()?;

    if cols == 0 || rows == 0 {
        return Err(zero_sized_terminal_grid_error());
    }
    Ok((cols, rows))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn launch_server_daemon_command(command: &mut std::process::Command) -> std::io::Result<u32> {
    command.spawn().map(|child| child.id())
}

/// Starts the daemon through launchd, so quitting the terminal app that
/// started it does not take the server down (herdr#4920). Over SSH, or when
/// launchd cannot carry the command exactly, it spawns a detached child.
/// Returns the child's pid, or 0 when launchd started it.
#[cfg(target_os = "macos")]
pub fn launch_server_daemon_command(command: &mut std::process::Command) -> std::io::Result<u32> {
    match macos::spawn_launchd_job(command) {
        Ok(_label) => Ok(0),
        Err(err) => {
            tracing::info!(%err, "starting the server directly instead of through launchd");
            command.spawn().map(|child| child.id())
        }
    }
}

/// First step of a server process; see `launch_server_daemon_command`.
/// Returns a warning to log once logging is initialized.
#[cfg(target_os = "macos")]
pub(crate) fn leave_launcher_job() -> Option<String> {
    macos::leave_launchd_job()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn leave_launcher_job() -> Option<String> {
    None
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn prepare_server_process(_handoff_import: bool) -> std::io::Result<bool> {
    Ok(false)
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
pub fn detach_server_daemon_command(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    #[cfg(target_os = "macos")]
    macos::configure_server_daemon_context(command);

    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
pub fn current_process_is_detached_server_daemon() -> bool {
    unsafe { libc::getsid(0) == libc::getpid() }
}

/// Raised by the SIGWINCH handler, consumed by the host resize watcher.
#[cfg(unix)]
static TERMINAL_RESIZE_SIGNALLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn record_terminal_resize_signal(_signal: libc::c_int) {
    TERMINAL_RESIZE_SIGNALLED.store(true, std::sync::atomic::Ordering::Release);
}

/// Records SIGWINCH events that size polling can miss.
#[cfg(unix)]
pub(crate) fn watch_terminal_resize_signal() {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction =
        record_terminal_resize_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // Keep blocking stdin and socket reads from failing with EINTR.
    action.sa_flags = libc::SA_RESTART;
    unsafe {
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGWINCH, &action, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
pub(crate) fn watch_terminal_resize_signal() {}

/// Returns whether a terminal size change was signalled since the last call.
#[cfg(unix)]
pub(crate) fn take_terminal_resize_signal() -> bool {
    TERMINAL_RESIZE_SIGNALLED.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// Windows relies on size polling.
#[cfg(not(unix))]
pub(crate) fn take_terminal_resize_signal() -> bool {
    false
}

#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardCommand {
    pub program: &'static str,
    pub args: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardImage {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LimitedRead {
    Empty,
    Complete(Vec<u8>),
    Oversized,
}

pub(crate) fn read_limited_reader(
    mut reader: impl std::io::Read,
    max_bytes: usize,
) -> std::io::Result<LimitedRead> {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8192];

    while bytes.len() < max_bytes {
        let remaining = max_bytes - bytes.len();
        let read_len = remaining.min(buffer.len());
        let bytes_read = match reader.read(&mut buffer[..read_len]) {
            Ok(bytes_read) => bytes_read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if bytes_read == 0 {
            return if bytes.is_empty() {
                Ok(LimitedRead::Empty)
            } else {
                Ok(LimitedRead::Complete(bytes))
            };
        }
        bytes.extend_from_slice(&buffer[..bytes_read]);
    }

    let mut sentinel = [0_u8; 1];
    loop {
        return match reader.read(&mut sentinel) {
            Ok(0) if bytes.is_empty() => Ok(LimitedRead::Empty),
            Ok(0) => Ok(LimitedRead::Complete(bytes)),
            Ok(_) => Ok(LimitedRead::Oversized),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => Err(err),
        };
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RemoteSshConfigPaths {
    pub(crate) user_config: Option<std::path::PathBuf>,
    pub(crate) system_config: Option<std::path::PathBuf>,
    pub(crate) multiplexing: bool,
}

pub(crate) const REMOTE_BRIDGE_IDLE_TIMEOUT_SUPPORTED: bool = cfg!(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos"
));

#[cfg(unix)]
mod remote_bridge;
#[cfg(all(test, unix))]
mod remote_bridge_tests;
#[cfg(unix)]
mod unix_common;
/// Other Unix platforms keep their existing input admission policy.
/// Their _PC_MAX_CANON values need not describe the actual queue capacity.
#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Clone, Default)]
pub(crate) struct PtyInputGuard;

#[cfg(all(unix, not(target_os = "macos")))]
impl PtyInputGuard {
    pub(crate) fn new(_master: &std::sync::Arc<std::fs::File>) -> Self {
        Self
    }

    pub(crate) fn validate(&self, _bytes: &[u8]) -> std::io::Result<()> {
        Ok(())
    }
}
#[cfg(unix)]
pub(crate) mod unix_image_files;
#[cfg(unix)]
pub(crate) use unix_common::{
    begin_cli_output, end_cli_output, forward_remote_bridge_stdio, ignore_server_hangup,
    local_stream_peer_description, spawn_server_signal_monitor, ChildPipe, RemoteBridgeWake,
};

mod client_state;
pub(crate) use client_state::{create_private_state_file, replace_file, sync_parent_directory};

#[cfg(not(unix))]
pub(crate) fn begin_cli_output() {}

#[cfg(not(unix))]
pub(crate) fn end_cli_output() {}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub use linux::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(not(windows))]
pub(crate) use process_cwd as pane_process_cwd;

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "windows"
)))]
mod fallback;
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "windows"
)))]
pub use fallback::*;

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
pub(crate) fn available_pane_shell_from_job(child_pid: u32, job: ForegroundJob) -> Option<String> {
    if job.process_group_id != child_pid
        || job.processes.iter().any(|process| process.pid != child_pid)
    {
        return None;
    }
    job.processes
        .into_iter()
        .find(|process| process.pid == child_pid)
        .map(|process| process.name)
        .filter(|name| is_pane_shell_process_name(name))
}

fn normalized_process_name(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim_start_matches('-')
        .trim_end_matches(".exe")
        .to_ascii_lowercase()
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
pub(crate) fn is_powershell_process_name(name: &str) -> bool {
    matches!(
        normalized_process_name(name).as_str(),
        "pwsh" | "powershell"
    )
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
pub(crate) fn interactive_unix_shell_command(
    argv: &[String],
    shell_name: &str,
    quote_posix_arg: fn(&str) -> String,
) -> Option<String> {
    let quote = if is_powershell_process_name(shell_name) {
        quote_powershell_arg
    } else {
        quote_posix_arg
    };
    let mut parts = argv.iter();
    let mut command = quote(parts.next()?);
    for part in parts {
        command.push(' ');
        command.push_str(&quote(part));
    }
    Some(command)
}

pub(crate) fn quote_powershell_arg(value: &str) -> String {
    if !value.is_empty()
        && !value.starts_with('-')
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'_' | b'-' | b'.' | b'/' | b':' | b'+' | b'=')
        })
    {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "''"))
}

pub(crate) fn quote_windows_command_line_arg(value: &str) -> String {
    if !value.is_empty()
        && !value
            .chars()
            .any(|ch| matches!(ch, ' ' | '\t' | '\n' | '\x0b' | '"'))
    {
        return value.to_string();
    }

    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for ch in value.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        if ch == '"' {
            quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
        } else {
            quoted.push_str(&"\\".repeat(backslashes));
        }
        backslashes = 0;
        quoted.push(ch);
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

pub(crate) fn is_pane_shell_process_name(name: &str) -> bool {
    let normalized = normalized_process_name(name);
    matches!(
        normalized.as_str(),
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "fish"
            | "ksh"
            | "mksh"
            | "csh"
            | "tcsh"
            | "elvish"
            | "xonsh"
            | "nu"
            | "pwsh"
            | "powershell"
            | "cmd"
    )
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
pub fn process_agent_hint(_pid: u32) -> Option<crate::detect::Agent> {
    None
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
pub(crate) fn parse_agent_env_hint(environ: &[u8]) -> Option<crate::detect::Agent> {
    for record in environ.split(|&byte| byte == 0) {
        let Some(value) = record.strip_prefix(b"HERDR_AGENT=") else {
            continue;
        };
        return crate::detect::parse_agent_label(std::str::from_utf8(value).ok()?);
    }
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[derive(Debug)]
pub(crate) struct InputSourceRestore;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn switch_to_ascii_input_source() -> Option<InputSourceRestore> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn pump_input_source_runloop() {}

/// Switches the host keyboard input source while prefix mode is active.
///
/// `App` drives this through a trait so the prefix-mode transitions can be
/// tested with a fake, without touching the real macOS APIs or leaking a
/// platform-specific restore type into `App`.
pub(crate) trait PrefixInputSource {
    /// Switch to an ASCII-capable input source for prefix commands. No-op if
    /// the current source is already ASCII-capable, the platform is
    /// unsupported, or the switch fails. Calling it again before `restore`
    /// keeps the source saved by the first call.
    fn switch_to_ascii(&mut self);

    /// Restore whatever `switch_to_ascii` saved. No-op if nothing was switched.
    fn restore(&mut self);
}

/// Production [`PrefixInputSource`] backed by the per-platform API.
#[derive(Default)]
pub(crate) struct RealPrefixInputSource {
    restore: Option<InputSourceRestore>,
}

impl PrefixInputSource for RealPrefixInputSource {
    fn switch_to_ascii(&mut self) {
        if self.restore.is_none() {
            // Drain pending input-source-change notifications so the read below is fresh (see
            // `pump_input_source_runloop`); a no-op on non-macOS.
            pump_input_source_runloop();
            self.restore = switch_to_ascii_input_source();
        }
    }

    fn restore(&mut self) {
        let _ = self.restore.take();
    }
}

#[cfg(not(unix))]
pub(crate) fn shared_ssh_control_path(
    _namespace: &std::path::Path,
    _target: &str,
) -> std::io::Result<std::path::PathBuf> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "interactive SSH recovery requires Unix OpenSSH multiplexing",
    ))
}

#[cfg(all(test, any(unix, windows)))]
#[test]
fn child_exit_classification_only_checkpoints_interruptions() {
    for code in [0, 1, 130, 255, 0xC0000005] {
        let reason = classify_child_exit(&portable_pty::ExitStatus::with_exit_code(code));
        assert_eq!(reason, ChildExitReason::Exited, "exit code {code:#x}");
        assert!(!reason.requires_session_checkpoint());
    }
    #[cfg(windows)]
    let status = portable_pty::ExitStatus::with_exit_code(0xC000013A);
    #[cfg(not(windows))]
    let status = portable_pty::ExitStatus::with_signal("Terminated: 15");
    assert_eq!(classify_child_exit(&status), ChildExitReason::Interrupted);
    assert!(classify_child_exit(&status).requires_session_checkpoint());
    #[cfg(unix)]
    assert!(ChildExitReason::Handoff.requires_session_checkpoint());
    assert!(!ChildExitReason::WaitFailed.requires_session_checkpoint());
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn live_pane_process_group_rejects_processes_outside_the_pane_session() {
        use std::os::unix::process::CommandExt;

        let mut detached = std::process::Command::new("sleep");
        detached.arg("30");
        // SAFETY: setsid is async-signal-safe and touches only the child.
        unsafe {
            detached.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut detached = detached.spawn().expect("spawn detached");
        let token = process_start_token(detached.id()).expect("start token");
        let mut gone = std::process::Command::new("true").spawn().expect("spawn");
        let gone_pid = gone.id();
        gone.wait().expect("reap");

        assert_eq!(
            live_pane_process_group(std::process::id(), detached.id(), token),
            None,
            "a live process in another terminal session"
        );
        assert_eq!(
            live_pane_process_group(gone_pid, detached.id(), token),
            None,
            "a pane shell that is gone"
        );
        let _ = detached.kill();
        let _ = detached.wait();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn live_pane_process_group_follows_the_agent_process_not_its_job() {
        use std::os::unix::process::CommandExt;

        let shell_pid = std::process::id();
        let mut wrapper = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .expect("spawn wrapper");
        let job = wrapper.id();
        let mut agent = std::process::Command::new("sleep")
            .arg("30")
            .process_group(job as i32)
            .spawn()
            .expect("spawn agent");
        let agent_pid = agent.id();
        let token = process_start_token(agent_pid).expect("agent start token");
        let wrapper_token = process_start_token(job).expect("wrapper start token");

        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token),
            Some(job)
        );
        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token + 1),
            None,
            "a reused pid has a different start token"
        );
        unsafe {
            libc::kill(agent_pid as libc::pid_t, libc::SIGSTOP);
        }
        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token),
            Some(job)
        );

        unsafe {
            libc::kill(agent_pid as libc::pid_t, libc::SIGKILL);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while live_pane_process_group(shell_pid, agent_pid, token).is_some()
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            live_pane_process_group(shell_pid, agent_pid, token),
            None,
            "an unreaped agent must not count as alive while its wrapper lives"
        );
        assert_eq!(
            live_pane_process_group(shell_pid, job, wrapper_token),
            Some(job)
        );
        agent.wait().expect("reap agent");
        assert_eq!(live_pane_process_group(shell_pid, agent_pid, token), None);
        let _ = wrapper.kill();
        let _ = wrapper.wait();
    }

    #[test]
    fn terminal_resize_signal_is_recorded_once_per_delivery() {
        watch_terminal_resize_signal();
        assert!(!take_terminal_resize_signal());

        unsafe {
            libc::raise(libc::SIGWINCH);
        }

        assert!(take_terminal_resize_signal());
        assert!(!take_terminal_resize_signal());
    }

    #[test]
    fn pane_shell_process_names_reject_exec_replacement_programs() {
        for shell in ["bash", "-zsh", "/bin/fish", "pwsh", "powershell.exe"] {
            assert!(is_pane_shell_process_name(shell), "{shell}");
        }
        for program in ["vim", "nvim", "cargo", "test-runner", "opencode"] {
            assert!(!is_pane_shell_process_name(program), "{program}");
        }
    }

    #[test]
    fn detached_custom_command_preserves_unix_login_shell_flag() {
        let cmd = detached_custom_command_process("echo hello");
        let shell = command_shell();
        assert_eq!(cmd.get_program(), std::ffi::OsStr::new(shell));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("-lc"),
                std::ffi::OsStr::new("echo hello")
            ]
        );
    }

    #[test]
    fn pane_custom_command_builder_preserves_unix_shell_flag() {
        let shell = command_shell();
        let expected: Vec<std::ffi::OsString> =
            vec![shell.into(), "-c".into(), "echo hello".into()];
        assert_eq!(
            pane_custom_command_pty_builder("echo hello").get_argv(),
            &expected
        );
    }

    #[cfg(target_os = "android")]
    #[test]
    fn platform_selectors_wire_the_android_provider_policy() {
        assert_eq!(DEFAULT_PANE_SHELL, android::DEFAULT_PANE_SHELL);
        assert_eq!(command_shell(), android::COMMAND_SHELL);
        assert_eq!(remote_ssh_config_system_path(), android::SYSTEM_SSH_CONFIG);
        assert_eq!(remote_ssh_multiplexing_enabled(), android::SSH_MULTIPLEXING);
        assert_eq!(remote_ssh_tmp_fallback_enabled(), android::SSH_TMP_FALLBACK);
        assert_eq!(
            remote_bridge_tmp_fallback_enabled(),
            android::REMOTE_BRIDGE_TMP_FALLBACK
        );
        assert_eq!(
            self_update_disabled_message(),
            android::SELF_UPDATE_DISABLED_MESSAGE
        );
        assert_eq!(
            background_update_checks_enabled(),
            android::BACKGROUND_UPDATE_CHECKS
        );
        assert_eq!(app_path_policy(), android::APP_PATHS);
        assert_eq!(process_inspection_capability(), android::PROCESS_INSPECTION);
        assert_eq!(
            process_open_file_inspection_capability(),
            android::PROCESS_OPEN_FILE_INSPECTION
        );
        assert_eq!(pty_capability(), android::PTY);
        assert_eq!(host_power_monitor_capability(), android::HOST_POWER_MONITOR);
        assert_eq!(
            host_shutdown_monitor_capability(),
            android::HOST_SHUTDOWN_MONITOR
        );
        assert_eq!(wsl_detection_enabled(), android::WSL_DETECTION);
        assert_eq!(self_update_capability(), android::IN_APP_SELF_UPDATE);
        assert_eq!(
            background_update_capability(),
            if android::BACKGROUND_UPDATE_CHECKS {
                CapabilitySupport::Supported
            } else {
                CapabilitySupport::Disabled
            }
        );
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    #[test]
    fn parse_agent_env_hint_accepts_known_agents() {
        assert_eq!(
            parse_agent_env_hint(b"PATH=/bin\0HERDR_AGENT=claude\0TERM=xterm\0"),
            Some(crate::detect::Agent::Claude)
        );
        assert_eq!(
            parse_agent_env_hint(b"HERDR_AGENT=codex"),
            Some(crate::detect::Agent::Codex)
        );
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    #[test]
    fn parse_agent_env_hint_ignores_missing_or_unknown_agents() {
        assert_eq!(parse_agent_env_hint(b"PATH=/bin\0TERM=xterm\0"), None);
        assert_eq!(parse_agent_env_hint(b"HERDR_AGENT=not-an-agent\0"), None);
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    #[test]
    fn interactive_shell_command_quotes_for_posix_and_powershell() {
        let argv = vec![
            "pi".into(),
            String::new(),
            "two words".into(),
            "a'b".into(),
            "$HOME".into(),
            "semi;colon".into(),
            "@options".into(),
        ];
        assert_eq!(
            interactive_shell_command(&argv, "bash").as_deref(),
            Some("pi '' 'two words' 'a'\\''b' '$HOME' 'semi;colon' @options")
        );
        assert_eq!(
            interactive_shell_command(&argv, "pwsh").as_deref(),
            Some("pi '' 'two words' 'a''b' '$HOME' 'semi;colon' '@options'")
        );
    }

    #[test]
    fn read_limited_reader_returns_complete_data_under_limit() {
        let input = std::io::Cursor::new(b"image".to_vec());
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Complete(b"image".to_vec())
        );
    }

    #[test]
    fn read_limited_reader_returns_empty_for_empty_input() {
        let input = std::io::Cursor::new(Vec::<u8>::new());
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Empty
        );
    }

    #[test]
    fn read_limited_reader_accepts_data_exactly_at_limit() {
        let input = std::io::Cursor::new(b"four".to_vec());
        assert_eq!(
            read_limited_reader(input, 4).expect("limited read"),
            LimitedRead::Complete(b"four".to_vec())
        );
    }

    #[test]
    fn read_limited_reader_rejects_data_over_limit() {
        let input = std::io::Cursor::new(b"oversized".to_vec());
        assert_eq!(
            read_limited_reader(input, 4).expect("limited read"),
            LimitedRead::Oversized
        );
    }

    #[test]
    fn read_limited_reader_retries_interrupted_reads() {
        struct InterruptedOnce {
            interrupted: bool,
            inner: std::io::Cursor<Vec<u8>>,
        }

        impl std::io::Read for InterruptedOnce {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                self.inner.read(buffer)
            }
        }

        let input = InterruptedOnce {
            interrupted: false,
            inner: std::io::Cursor::new(b"image".to_vec()),
        };
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Complete(b"image".to_vec())
        );
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn capability_support_availability_matches_semantics() {
        assert!(CapabilitySupport::Supported.available());
        assert!(CapabilitySupport::BestEffort.available());
        assert!(!CapabilitySupport::Disabled.available());
    }

    #[test]
    fn platform_capabilities_match_platform_provider_selectors() {
        let capabilities = capabilities();
        assert_eq!(
            capabilities.process_inspection,
            process_inspection_capability()
        );
        assert_eq!(
            capabilities.process_open_file_inspection,
            process_open_file_inspection_capability()
        );
        assert_eq!(capabilities.pty, pty_capability());
        assert_eq!(capabilities.app_paths, app_path_policy());
        assert_eq!(capabilities.in_app_self_update, self_update_capability());
        assert_eq!(
            capabilities.background_update_checks,
            background_update_capability()
        );
        assert_eq!(
            capabilities.in_app_self_update.available(),
            self_update_disabled_message().is_none()
        );
        assert_eq!(
            capabilities.background_update_checks.available(),
            background_update_checks_enabled()
        );
        assert!(capabilities.app_paths.honors_xdg_env);
        assert!(capabilities.app_paths.home_fallback);
        if cfg!(any(unix, windows)) {
            assert_eq!(capabilities.pty, CapabilitySupport::Supported);
        } else {
            assert_eq!(capabilities.pty, CapabilitySupport::Disabled);
        }
        if cfg!(any(target_os = "linux", target_os = "android")) {
            assert!(capabilities.process_inspection.available());
            assert!(capabilities.process_open_file_inspection.available());
        } else if cfg!(any(target_os = "macos", target_os = "windows")) {
            assert!(capabilities.process_inspection.available());
            assert_eq!(
                capabilities.process_open_file_inspection,
                CapabilitySupport::Disabled
            );
        } else {
            assert_eq!(capabilities.process_inspection, CapabilitySupport::Disabled);
            assert_eq!(
                capabilities.process_open_file_inspection,
                CapabilitySupport::Disabled
            );
        }
        assert_eq!(
            host_power_monitor_capability().available(),
            !cfg!(target_os = "android")
                && cfg!(any(target_os = "linux", target_os = "macos", windows))
        );
        assert_eq!(
            host_shutdown_monitor_capability().available(),
            !cfg!(target_os = "android") && cfg!(any(target_os = "linux", target_os = "macos"))
        );
        if let Some(message) = self_update_disabled_message() {
            assert!(message.starts_with("self-update is disabled"));
        }
    }

    #[test]
    fn unsupported_capability_fails_cleanly_for_every_target() {
        let error = ensure_capability_supported(CapabilitySupport::Disabled, "test feature")
            .expect_err("disabled capability must fail");
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("test feature"));
        assert!(ensure_capability_supported(CapabilitySupport::Supported, "test feature").is_ok());
        assert!(ensure_capability_supported(CapabilitySupport::BestEffort, "test feature").is_ok());
    }

    #[test]
    fn process_probes_degrade_cleanly_for_zero_pid_on_every_target() {
        assert!(process_cwd(0).is_none());
        assert!(process_open_file_paths(0).is_empty());
        assert!(session_processes(0).is_empty());
    }
}
