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

use super::{ClientEndpointId, ProfileId, SavedSocketEndpoint, SavedSshEndpoint};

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

/// A saved remote profile of any transport kind: the only shape core code
/// (supervisor, shell, diagnostics, CLI routing) ever handles. The catalog
/// stores each kind in its own typed array; that (de)serialization boundary
/// is the one place kinds are enumerated outside the providers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TransportProfile {
    Ssh(SavedSshEndpoint),
    Socket(SavedSocketEndpoint),
}

macro_rules! delegate {
    ($self:ident, $method:ident) => {
        match $self {
            Self::Ssh(profile) => profile.$method(),
            Self::Socket(profile) => profile.$method(),
        }
    };
}

impl TransportProfile {
    pub(crate) fn endpoint_id(&self) -> ClientEndpointId {
        match self {
            Self::Ssh(profile) => ClientEndpointId::Ssh(profile.id.clone()),
            Self::Socket(profile) => ClientEndpointId::Socket(profile.id.clone()),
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
            _ => false,
        }
    }

    pub(crate) fn open_stream(&self, cancelled: &Arc<AtomicBool>) -> io::Result<OpenedStream> {
        match self {
            Self::Ssh(profile) => profile.open_stream(cancelled),
            Self::Socket(profile) => profile.open_stream(cancelled),
        }
    }

    pub(crate) fn probe(&self) -> Result<(), ProbeFailure> {
        match self {
            Self::Ssh(profile) => profile.probe(),
            Self::Socket(profile) => profile.probe(),
        }
    }

    pub(crate) fn classify_failure(&self, error: &io::Error) -> FailureClass {
        match self {
            Self::Ssh(profile) => profile.classify_failure(error),
            Self::Socket(profile) => profile.classify_failure(error),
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
