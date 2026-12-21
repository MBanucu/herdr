//! Transport providers for remote endpoints.
//!
//! The core owns endpoint identity and trust, the saved-machine catalog,
//! supervisor lifecycle and reconnect policy, the handshake, presentation,
//! and `--machine` routing. A provider supplies only what differs per way of
//! reaching a remote server: its validated configuration (stored in the
//! catalog), optional interactive preparation, opening one duplex byte
//! stream, classifying connection failures, and a credential-free target
//! description. Providers are compile-time implementations behind this
//! trait; external extensibility is the command provider's subprocess
//! boundary, never loaded code in the data plane.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    ClientEndpointId, ProfileId, SavedCommandEndpoint, SavedSocketEndpoint, SavedSshEndpoint,
};

/// Whether a failed connection attempt may succeed on its own later
/// (transient) or needs the user to change something first (terminal).
/// The core turns this into reconnect policy; a transient failure is never
/// a configuration error and never drops the profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureClass {
    Transient,
    Terminal,
}

/// One opened duplex byte stream to a remote server, plus the lifetime
/// guard that keeps whatever carries it (an SSH bridge, a child process)
/// alive exactly as long as the connection.
pub(crate) struct OpenedStream {
    pub(crate) stream: crate::ipc::LocalStream,
    pub(crate) lifetime: Box<dyn Send>,
}

/// The transport provider contract. Implemented by each saved profile type;
/// the core talks to providers only through this trait and the
/// [`TransportProfile`] dispatch enum.
pub(crate) trait TransportProvider {
    /// Stable kind name for list/status output and storage keys.
    fn kind(&self) -> &'static str;
    fn profile_id(&self) -> &ProfileId;
    fn label(&self) -> &str;
    fn enabled(&self) -> bool;
    /// Human-readable target for list/status output. No credentials.
    fn target_description(&self) -> String;
    /// Session-like qualifier for identity strings, empty when the
    /// transport has no session concept.
    fn session_description(&self) -> String {
        String::new()
    }
    /// Whether connecting may need the terminal first (authentication,
    /// preparing a remote installation). Only SSH may do this.
    fn requires_interactive_preparation(&self) -> bool {
        false
    }
    /// Cap on the reconnect backoff ladder, when the transport can return
    /// quickly on its own (a forwarded socket reappearing).
    fn retry_delay_cap(&self) -> Option<Duration> {
        None
    }
    /// Whether `other` describes the same connection, so a live connection
    /// survives a catalog reload that only renamed the profile.
    fn same_connection(&self, other: &Self) -> bool
    where
        Self: Sized;
    /// Open the duplex byte stream. `cancelled` aborts a stuck attempt.
    fn open_stream(&self, cancelled: &Arc<AtomicBool>) -> io::Result<OpenedStream>;
    /// Classify a failure from opening the stream or handshaking over it.
    fn classify_failure(&self, error: &io::Error) -> FailureClass {
        classify_failure_default(error)
    }
    /// API socket path when `--machine` commands can talk to the server
    /// directly, without a bridge process.
    fn direct_api_socket(&self) -> Option<PathBuf> {
        None
    }
    /// Reachability check for `machine status`, with its own timeout.
    /// The default probes the direct API socket when there is one.
    fn probe(&self) -> Result<(), ProbeFailure> {
        let Some(path) = self.direct_api_socket() else {
            return Err(ProbeFailure {
                message: format!("machine '{}' cannot be probed directly", self.label()),
                auth_required: false,
            });
        };
        let client = crate::api::client::ApiClient::for_target(
            crate::api::client::ConnectionTarget::SocketPath(path),
        );
        client
            .status_with_timeout(Duration::from_secs(5))
            .map(|_| ())
            .map_err(|error| ProbeFailure {
                message: error.to_string(),
                auth_required: false,
            })
    }
}

/// Why a status probe failed, in presentation-ready form.
pub(crate) struct ProbeFailure {
    pub(crate) message: String,
    pub(crate) auth_required: bool,
}

/// Default classification: configuration and protocol problems are
/// terminal; network-shaped failures may heal on their own.
pub(crate) fn classify_failure_default(error: &io::Error) -> FailureClass {
    if matches!(
        error.kind(),
        io::ErrorKind::InvalidInput
            | io::ErrorKind::InvalidData
            | io::ErrorKind::NotFound
            | io::ErrorKind::PermissionDenied
            | io::ErrorKind::Unsupported
    ) {
        FailureClass::Terminal
    } else {
        FailureClass::Transient
    }
}

impl TransportProvider for SavedSshEndpoint {
    fn kind(&self) -> &'static str {
        "ssh"
    }
    fn profile_id(&self) -> &ProfileId {
        &self.id
    }
    fn label(&self) -> &str {
        &self.label
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn target_description(&self) -> String {
        self.target.clone()
    }
    fn session_description(&self) -> String {
        self.session.clone()
    }
    fn requires_interactive_preparation(&self) -> bool {
        true
    }
    fn same_connection(&self, other: &Self) -> bool {
        self.id == other.id && self.target == other.target && self.session == other.session
    }
    fn open_stream(&self, cancelled: &Arc<AtomicBool>) -> io::Result<OpenedStream> {
        let connected = crate::remote::connect_saved_ssh(
            self.id.as_str(),
            &self.target,
            &self.session,
            Arc::clone(cancelled),
        )?;
        Ok(OpenedStream {
            stream: connected.stream,
            lifetime: Box::new(connected.bridge),
        })
    }
    fn probe(&self) -> Result<(), ProbeFailure> {
        crate::remote::check_saved_ssh(&self.target, &self.session).map_err(|error| {
            let message = error.to_string();
            ProbeFailure {
                auth_required: crate::remote::ssh_error_requires_authentication(&message),
                message,
            }
        })
    }
    fn classify_failure(&self, error: &io::Error) -> FailureClass {
        if crate::remote::saved_ssh_failure_needs_attention(error) {
            FailureClass::Terminal
        } else {
            FailureClass::Transient
        }
    }
}

impl TransportProvider for SavedSocketEndpoint {
    fn kind(&self) -> &'static str {
        "socket"
    }
    fn profile_id(&self) -> &ProfileId {
        &self.id
    }
    fn label(&self) -> &str {
        &self.label
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn target_description(&self) -> String {
        self.path.display().to_string()
    }
    fn session_description(&self) -> String {
        self.path.display().to_string()
    }
    fn retry_delay_cap(&self) -> Option<Duration> {
        // A restored forward should reconnect promptly, like Local.
        Some(Duration::from_secs(30))
    }
    fn same_connection(&self, other: &Self) -> bool {
        self.id == other.id && self.path == other.path
    }
    fn open_stream(&self, cancelled: &Arc<AtomicBool>) -> io::Result<OpenedStream> {
        let path = self.client_socket_path();
        let stream = crate::ipc::connect_local_stream_cancellable(
            &path,
            cancelled,
            Instant::now() + super::super::handshake::LOCAL_HANDSHAKE_READ_TIMEOUT,
        )
        .map_err(|error| {
            // A forwarded socket that is absent or stale is transient:
            // the forward may return without any profile change.
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) {
                io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    format!(
                        "socket machine '{}' is unavailable at {}; waiting for its socket to return",
                        self.label,
                        path.display()
                    ),
                )
            } else {
                error
            }
        })?;
        Ok(OpenedStream {
            stream,
            lifetime: Box::new(()),
        })
    }
    fn classify_failure(&self, error: &io::Error) -> FailureClass {
        if matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
        ) {
            FailureClass::Transient
        } else {
            classify_failure_default(error)
        }
    }
    fn direct_api_socket(&self) -> Option<PathBuf> {
        Some(self.path.clone())
    }
    fn probe(&self) -> Result<(), ProbeFailure> {
        let client = crate::api::client::ApiClient::for_target(
            crate::api::client::ConnectionTarget::SocketPath(self.path.clone()),
        );
        client
            .status_with_timeout(Duration::from_secs(5))
            .map(|_| ())
            .map_err(|error| ProbeFailure {
                message: format!(
                    "socket machine '{}' is unavailable at {}: {error}",
                    self.label,
                    self.path.display()
                ),
                auth_required: false,
            })
    }
}

/// Which protocol a command bridge is expected to carry. Passed to the
/// command as `HERDR_BRIDGE_KIND` so one saved command can serve both the
/// TUI stream and `--machine` API commands when it wraps a choice of
/// remote sockets; a plain socket bridge ignores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BridgeKind {
    Client,
    Api,
}

impl BridgeKind {
    fn env_value(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Api => "api",
        }
    }
}

/// A spawned command bridging a private local socket to its stdin/stdout.
/// The child is killed and reaped when the bridge is dropped, which is
/// when the connection is retired, disabled, removed, or the client
/// exits; its stderr is drained (never mixed into the protocol stream)
/// and the tail is kept for diagnostics.
pub(crate) struct CommandBridge {
    socket_path: PathBuf,
    socket_identity: crate::ipc::SocketFileIdentity,
    stop: Arc<AtomicBool>,
    stderr_tail: Arc<std::sync::Mutex<String>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl CommandBridge {
    pub(crate) fn start(label: &str, command: &[String], kind: BridgeKind) -> io::Result<Self> {
        use std::process::{Command, Stdio};
        use std::sync::atomic::AtomicU64;

        static NEXT_BRIDGE: AtomicU64 = AtomicU64::new(1);
        let sequence = NEXT_BRIDGE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let socket_path = crate::config::state_dir()
            .join("client")
            .join("command-bridges")
            .join(format!("{}-{sequence}.sock", std::process::id()));
        crate::ipc::prepare_socket_path(&socket_path, |path| {
            format!("command bridge is already listening at {}", path.display())
        })?;
        let listener = crate::ipc::bind_private_local_listener(&socket_path)?;
        let socket_identity = crate::ipc::socket_file_identity(&socket_path)?;
        if let Err(error) = crate::ipc::restrict_socket_permissions(&socket_path, 0o600) {
            let _ = crate::ipc::remove_socket_file_if_owned(&socket_path, &socket_identity);
            return Err(error);
        }
        // Spawn synchronously so a missing executable fails here, where it
        // can be classified terminal, instead of as a handshake EOF.
        let mut child = Command::new(&command[0])
            .args(&command[1..])
            .env("HERDR_BRIDGE_KIND", kind.env_value())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                let _ = crate::ipc::remove_socket_file_if_owned(&socket_path, &socket_identity);
                io::Error::new(
                    error.kind(),
                    format!(
                        "command machine '{label}': failed to start '{}': {error}",
                        command[0]
                    ),
                )
            })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            io::Error::other(format!("command machine '{label}': child stdin missing"))
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            io::Error::other(format!("command machine '{label}': child stdout missing"))
        })?;
        let stderr_tail = Arc::new(std::sync::Mutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail = Arc::clone(&stderr_tail);
            std::thread::spawn(move || {
                use std::io::Read as _;
                let mut buffer = [0_u8; 4096];
                loop {
                    match stderr.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if let Ok(mut slot) = tail.lock() {
                                slot.push_str(&String::from_utf8_lossy(&buffer[..read]));
                                if slot.len() > 4096 {
                                    let excess = slot.len() - 4096;
                                    slot.drain(..excess);
                                }
                            }
                        }
                    }
                }
            });
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread_label = label.to_owned();
        let thread = std::thread::spawn(move || {
            run_command_bridge(listener, child, stdin, stdout, &thread_label, &thread_stop);
        });
        Ok(Self {
            socket_path,
            socket_identity,
            stop,
            stderr_tail,
            thread: Some(thread),
        })
    }

    pub(crate) fn socket_path(&self) -> &PathBuf {
        &self.socket_path
    }

    pub(crate) fn stderr_tail(&self) -> String {
        self.stderr_tail
            .lock()
            .map(|slot| slot.trim().to_owned())
            .unwrap_or_default()
    }
}

impl Drop for CommandBridge {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        #[cfg(unix)]
        let _ = crate::ipc::remove_socket_file_if_owned(&self.socket_path, &self.socket_identity);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        #[cfg(windows)]
        let _ = crate::ipc::remove_socket_file_if_owned(&self.socket_path, &self.socket_identity);
    }
}

fn run_command_bridge(
    listener: crate::ipc::PrivateLocalListener,
    mut child: std::process::Child,
    mut child_stdin: std::process::ChildStdin,
    mut child_stdout: std::process::ChildStdout,
    label: &str,
    stop: &AtomicBool,
) {
    use interprocess::TryClone as _;
    use std::io::{Read as _, Write as _};
    use std::sync::atomic::Ordering;

    #[cfg(unix)]
    use interprocess::local_socket::traits::Listener as _;
    #[cfg(unix)]
    {
        let _ =
            listener.set_nonblocking(interprocess::local_socket::ListenerNonblockingMode::Accept);
    }
    // One connection per bridge, like the SSH bridge: the supervisor or
    // the API client connects once, and teardown drops the whole bridge.
    let stream = loop {
        if stop.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        match listener.accept() {
            Ok(stream) => break stream,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                // An early child exit before anyone connects ends the
                // bridge; the connect side then fails and the core backs
                // off instead of hot-looping.
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                tracing::warn!(%error, label, "command bridge listener failed");
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    };
    let upload_stop = Arc::new(AtomicBool::new(false));
    let upload = {
        let mut reader = match stream.try_clone() {
            Ok(reader) => reader,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        };
        let upload_stop = Arc::clone(&upload_stop);
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 16 * 1024];
            loop {
                if upload_stop.load(Ordering::Acquire) {
                    break;
                }
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if child_stdin.write_all(&buffer[..read]).is_err()
                            || child_stdin.flush().is_err()
                        {
                            break;
                        }
                    }
                }
            }
            // Closing stdin tells well-behaved bridges to exit.
            drop(child_stdin);
        })
    };
    let mut writer = stream;
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        match child_stdout.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if writer.write_all(&buffer[..read]).is_err() || writer.flush().is_err() {
                    break;
                }
            }
        }
    }
    upload_stop.store(true, Ordering::Release);
    let _ = child.kill();
    let _ = child.wait();
    drop(writer);
    let _ = upload.join();
}

impl TransportProvider for super::SavedCommandEndpoint {
    fn kind(&self) -> &'static str {
        "command"
    }
    fn profile_id(&self) -> &ProfileId {
        &self.id
    }
    fn label(&self) -> &str {
        &self.label
    }
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn target_description(&self) -> String {
        self.command.join(" ")
    }
    fn session_description(&self) -> String {
        self.command.join(" ")
    }
    fn retry_delay_cap(&self) -> Option<Duration> {
        // Like a socket forward, a command bridge can come back quickly;
        // the backoff ladder still prevents an immediate-exit hot loop.
        Some(Duration::from_secs(30))
    }
    fn same_connection(&self, other: &Self) -> bool {
        self.id == other.id && self.command == other.command
    }
    fn open_stream(&self, cancelled: &Arc<AtomicBool>) -> io::Result<OpenedStream> {
        let bridge = CommandBridge::start(&self.label, &self.command, BridgeKind::Client)?;
        let stream = crate::ipc::connect_local_stream_cancellable(
            bridge.socket_path(),
            cancelled,
            Instant::now() + super::super::handshake::LOCAL_HANDSHAKE_READ_TIMEOUT,
        )?;
        Ok(OpenedStream {
            stream,
            lifetime: Box::new(bridge),
        })
    }
    fn classify_failure(&self, error: &io::Error) -> FailureClass {
        // Spawn failures (missing executable, permission) are terminal:
        // retrying cannot fix them. An early child exit surfaces as a
        // handshake EOF/refusal and stays transient under core backoff.
        classify_failure_default(error)
    }
    fn probe(&self) -> Result<(), ProbeFailure> {
        let bridge =
            CommandBridge::start(&self.label, &self.command, BridgeKind::Api).map_err(|error| {
                ProbeFailure {
                    message: error.to_string(),
                    auth_required: false,
                }
            })?;
        let client = crate::api::client::ApiClient::for_target(
            crate::api::client::ConnectionTarget::SocketPath(bridge.socket_path().clone()),
        );
        client
            .status_with_timeout(Duration::from_secs(5))
            .map(|_| ())
            .map_err(|error| {
                let tail = bridge.stderr_tail();
                ProbeFailure {
                    message: if tail.is_empty() {
                        format!("command machine '{}' is unavailable: {error}", self.label)
                    } else {
                        format!(
                            "command machine '{}' is unavailable: {error}; command stderr: {tail}",
                            self.label
                        )
                    },
                    auth_required: false,
                }
            })
    }
}

/// A saved remote profile of any transport kind: the only shape core code
/// (supervisor, shell, diagnostics, CLI routing) ever handles. The catalog
/// stores each kind in its own typed array; that (de)serialization boundary
/// is the one place kinds are enumerated outside the providers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TransportProfile {
    Ssh(SavedSshEndpoint),
    Socket(SavedSocketEndpoint),
    Command(SavedCommandEndpoint),
}

macro_rules! delegate {
    ($self:ident, $method:ident) => {
        match $self {
            Self::Ssh(profile) => profile.$method(),
            Self::Socket(profile) => profile.$method(),
            Self::Command(profile) => profile.$method(),
        }
    };
}

impl TransportProfile {
    pub(crate) fn endpoint_id(&self) -> ClientEndpointId {
        match self {
            Self::Ssh(profile) => ClientEndpointId::Ssh(profile.id.clone()),
            Self::Socket(profile) => ClientEndpointId::Socket(profile.id.clone()),
            Self::Command(profile) => ClientEndpointId::Command(profile.id.clone()),
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        delegate!(self, kind)
    }
    pub(crate) fn profile_id(&self) -> &ProfileId {
        delegate!(self, profile_id)
    }
    pub(crate) fn label(&self) -> &str {
        delegate!(self, label)
    }
    pub(crate) fn enabled(&self) -> bool {
        delegate!(self, enabled)
    }
    pub(crate) fn target_description(&self) -> String {
        delegate!(self, target_description)
    }
    pub(crate) fn session_description(&self) -> String {
        delegate!(self, session_description)
    }
    pub(crate) fn requires_interactive_preparation(&self) -> bool {
        delegate!(self, requires_interactive_preparation)
    }
    pub(crate) fn retry_delay_cap(&self) -> Option<Duration> {
        delegate!(self, retry_delay_cap)
    }
    pub(crate) fn direct_api_socket(&self) -> Option<PathBuf> {
        delegate!(self, direct_api_socket)
    }

    pub(crate) fn same_connection(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ssh(left), Self::Ssh(right)) => left.same_connection(right),
            (Self::Socket(left), Self::Socket(right)) => left.same_connection(right),
            (Self::Command(left), Self::Command(right)) => left.same_connection(right),
            _ => false,
        }
    }

    pub(crate) fn open_stream(&self, cancelled: &Arc<AtomicBool>) -> io::Result<OpenedStream> {
        match self {
            Self::Ssh(profile) => profile.open_stream(cancelled),
            Self::Socket(profile) => profile.open_stream(cancelled),
            Self::Command(profile) => profile.open_stream(cancelled),
        }
    }

    pub(crate) fn probe(&self) -> Result<(), ProbeFailure> {
        match self {
            Self::Ssh(profile) => profile.probe(),
            Self::Socket(profile) => profile.probe(),
            Self::Command(profile) => profile.probe(),
        }
    }

    pub(crate) fn classify_failure(&self, error: &io::Error) -> FailureClass {
        match self {
            Self::Ssh(profile) => profile.classify_failure(error),
            Self::Socket(profile) => profile.classify_failure(error),
            Self::Command(profile) => profile.classify_failure(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_classification_is_provider_specific() {
        let socket = SavedSocketEndpoint::new("muse", "/tmp/herdr-muse/herdr.sock").unwrap();
        // A vanished forward is transient for socket, terminal by default.
        let missing = io::Error::new(io::ErrorKind::NotFound, "no socket");
        assert_eq!(socket.classify_failure(&missing), FailureClass::Transient);
        assert_eq!(classify_failure_default(&missing), FailureClass::Terminal);
        let refused = io::Error::new(io::ErrorKind::ConnectionRefused, "refused");
        assert_eq!(socket.classify_failure(&refused), FailureClass::Transient);
        let protocol = io::Error::new(io::ErrorKind::InvalidData, "bad frame");
        assert_eq!(socket.classify_failure(&protocol), FailureClass::Terminal);

        let ssh = SavedSshEndpoint::new("phone", "phone-ts", "default").unwrap();
        assert!(ssh.requires_interactive_preparation());
        assert!(!socket.requires_interactive_preparation());
        assert_eq!(ssh.retry_delay_cap(), None);
        assert_eq!(socket.retry_delay_cap(), Some(Duration::from_secs(30)));
    }

    #[test]
    fn command_failure_classification() {
        let command =
            SavedCommandEndpoint::new("bridge", vec!["socat".into(), "-".into()]).unwrap();
        // Missing executable: terminal, retrying cannot fix it.
        let missing = io::Error::new(io::ErrorKind::NotFound, "no such file");
        assert_eq!(command.classify_failure(&missing), FailureClass::Terminal);
        // Early exit / refused stream: transient under core backoff.
        let refused = io::Error::new(io::ErrorKind::ConnectionRefused, "refused");
        assert_eq!(command.classify_failure(&refused), FailureClass::Transient);
        assert_eq!(command.kind(), "command");
        assert_eq!(command.target_description(), "socat -");
        assert!(!command.requires_interactive_preparation());
    }

    #[cfg(unix)]
    #[test]
    fn command_bridge_pumps_stdio_and_kills_child_on_drop() {
        use std::io::{Read as _, Write as _};
        // cat echoes stdin to stdout; stderr noise must not corrupt it.
        let profile = SavedCommandEndpoint::new(
            "echo",
            vec!["sh".into(), "-c".into(), "echo noise >&2; exec cat".into()],
        )
        .unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut opened = profile.open_stream(&cancelled).unwrap();
        opened.stream.write_all(b"ping").unwrap();
        opened.stream.flush().unwrap();
        let mut buffer = [0_u8; 4];
        opened.stream.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"ping");
        drop(opened);
        // A missing executable fails at open, classified terminal.
        let missing =
            SavedCommandEndpoint::new("missing", vec!["/definitely/not/a/real/program".into()])
                .unwrap();
        let error = missing.open_stream(&cancelled).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(missing.classify_failure(&error), FailureClass::Terminal);
    }

    #[test]
    fn profile_dispatch_describes_each_kind() {
        let ssh =
            TransportProfile::Ssh(SavedSshEndpoint::new("phone", "phone-ts", "default").unwrap());
        assert_eq!(ssh.kind(), "ssh");
        assert_eq!(ssh.target_description(), "phone-ts");
        assert_eq!(ssh.session_description(), "default");
        assert_eq!(ssh.direct_api_socket(), None);

        let socket = TransportProfile::Socket(
            SavedSocketEndpoint::new("muse", "/tmp/herdr-muse/herdr.sock").unwrap(),
        );
        assert_eq!(socket.kind(), "socket");
        assert_eq!(socket.target_description(), "/tmp/herdr-muse/herdr.sock");
        assert_eq!(
            socket.direct_api_socket(),
            Some(PathBuf::from("/tmp/herdr-muse/herdr.sock"))
        );
        assert!(!ssh.same_connection(&socket));
    }
}
