use std::collections::HashSet;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::{ProfileId, TransportProfile};

const CATALOG_VERSION: u32 = 1;
const SELECTION_VERSION: u32 = 1;
const MAX_CATALOG_BYTES: u64 = 64 * 1024;
const MAX_PROFILES: usize = 64;
pub(crate) const MAX_LABEL_BYTES: usize = 128;
const MAX_TARGET_BYTES: usize = 1024;
const MAX_SOCKET_PATH_BYTES: usize = 1024;
const MAX_COMMAND_ARGS: usize = 64;
const MAX_COMMAND_ARG_BYTES: usize = 1024;

fn validate_label(kind: &str, label: &str) -> Result<(), String> {
    if label.trim().is_empty() {
        return Err(format!("{kind} endpoint label cannot be empty"));
    }
    if label.len() > MAX_LABEL_BYTES || label.chars().any(char::is_control) {
        return Err(format!(
            "{kind} endpoint label must be at most {MAX_LABEL_BYTES} bytes and contain no control characters"
        ));
    }
    Ok(())
}

/// Expands a leading `~/` and makes the path absolute against the current
/// directory, so a saved socket profile never depends on the working
/// directory of a later client invocation.
pub(crate) fn normalize_socket_path(path: &str) -> Result<PathBuf, String> {
    if path.chars().any(char::is_control) {
        return Err("socket path must not contain control characters".into());
    }
    let home = || {
        std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| "cannot expand ~ in socket path without a home directory".to_string())
    };
    let expanded = if path == "~" {
        home()?
    } else if let Some(rest) = path.strip_prefix("~/") {
        home()?.join(rest)
    } else {
        PathBuf::from(path)
    };
    if expanded.as_os_str().is_empty() {
        return Err("socket path cannot be empty".into());
    }
    if expanded.is_absolute() {
        Ok(expanded)
    } else {
        let cwd = std::env::current_dir()
            .map_err(|error| format!("failed to resolve relative socket path: {error}"))?;
        Ok(cwd.join(expanded))
    }
}
static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedSshEndpoint {
    pub(crate) id: ProfileId,
    pub(crate) label: String,
    pub(crate) target: String,
    pub(crate) session: String,
    pub(crate) enabled: bool,
}

impl SavedSshEndpoint {
    pub(crate) fn new(
        label: impl Into<String>,
        target: impl Into<String>,
        session: impl Into<String>,
    ) -> Result<Self, String> {
        let profile = Self {
            id: ProfileId::generate(),
            label: label.into(),
            target: target.into(),
            session: session.into(),
            enabled: true,
        };
        profile.validate()?;
        Ok(profile)
    }

    fn validate(&self) -> Result<(), String> {
        ProfileId::parse(self.id.to_string())?;
        validate_label("SSH", &self.label)?;
        if self.target.len() > MAX_TARGET_BYTES || self.target.chars().any(char::is_control) {
            return Err(format!(
                "SSH target must be at most {MAX_TARGET_BYTES} bytes and contain no control characters"
            ));
        }
        crate::remote::validate_remote_target(&self.target).map(|_| ())?;
        let authority = self.target.strip_prefix("ssh://").unwrap_or(&self.target);
        if authority
            .rsplit_once('@')
            .is_some_and(|(userinfo, _)| userinfo.contains(':'))
        {
            return Err("SSH target must not contain a password".into());
        }
        crate::session::validate_name(&self.session)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedSocketEndpoint {
    pub(crate) id: ProfileId,
    pub(crate) label: String,
    /// Absolute path of the server's API socket. The client socket is derived
    /// from it the same way `HERDR_SOCKET_PATH` derivation works.
    pub(crate) path: PathBuf,
    pub(crate) enabled: bool,
}

impl SavedSocketEndpoint {
    pub(crate) fn new(label: impl Into<String>, path: &str) -> Result<Self, String> {
        let profile = Self {
            id: ProfileId::generate(),
            label: label.into(),
            path: normalize_socket_path(path)?,
            enabled: true,
        };
        profile.validate()?;
        Ok(profile)
    }

    pub(crate) fn client_socket_path(&self) -> PathBuf {
        crate::server::socket_paths::derive_client_socket_from_api_socket(&self.path)
    }

    fn validate(&self) -> Result<(), String> {
        ProfileId::parse(self.id.to_string())?;
        validate_label("socket", &self.label)?;
        let path = self.path.to_string_lossy();
        if path.is_empty() || !self.path.is_absolute() {
            return Err("socket endpoint path must be an absolute path".into());
        }
        if path.len() > MAX_SOCKET_PATH_BYTES || path.chars().any(char::is_control) {
            return Err(format!(
                "socket endpoint path must be at most {MAX_SOCKET_PATH_BYTES} bytes and contain no control characters"
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedCommandEndpoint {
    pub(crate) id: ProfileId,
    pub(crate) label: String,
    /// Command argv, executed directly without a shell. The command must
    /// bridge the herdr client protocol over its stdin/stdout; it is told
    /// which protocol is expected through `HERDR_BRIDGE_KIND`
    /// (`client` for the TUI stream, `api` for `--machine` commands).
    pub(crate) command: Vec<String>,
    pub(crate) enabled: bool,
}

impl SavedCommandEndpoint {
    pub(crate) fn new(label: impl Into<String>, command: Vec<String>) -> Result<Self, String> {
        let profile = Self {
            id: ProfileId::generate(),
            label: label.into(),
            command,
            enabled: true,
        };
        profile.validate()?;
        Ok(profile)
    }

    fn validate(&self) -> Result<(), String> {
        ProfileId::parse(self.id.to_string())?;
        validate_label("command", &self.label)?;
        if self.command.is_empty() {
            return Err("command endpoint requires a command to run".into());
        }
        if self.command.len() > MAX_COMMAND_ARGS {
            return Err(format!(
                "command endpoint accepts at most {MAX_COMMAND_ARGS} arguments"
            ));
        }
        for arg in &self.command {
            if arg.is_empty() {
                return Err("command endpoint arguments cannot be empty".into());
            }
            if arg.len() > MAX_COMMAND_ARG_BYTES || arg.chars().any(char::is_control) {
                return Err(format!(
                    "command endpoint arguments must be at most {MAX_COMMAND_ARG_BYTES} bytes and contain no control characters"
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EndpointCatalog {
    pub(crate) version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) selected_profile: Option<ProfileId>,
    #[serde(default)]
    pub(crate) ssh: Vec<SavedSshEndpoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) socket: Vec<SavedSocketEndpoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) command: Vec<SavedCommandEndpoint>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EndpointSelection {
    version: u32,
    selected_profile: Option<ProfileId>,
}

impl Default for EndpointCatalog {
    fn default() -> Self {
        Self {
            version: CATALOG_VERSION,
            selected_profile: None,
            ssh: Vec::new(),
            socket: Vec::new(),
            command: Vec::new(),
        }
    }
}

impl EndpointCatalog {
    pub(crate) fn load() -> Result<Self, String> {
        Self::load_from_paths(&catalog_path(), &selection_path())
    }

    pub(crate) fn load_profiles() -> Result<Self, String> {
        // Live clients keep their own selection, independent of other attached clients.
        Self::load_from_path(&catalog_path())
    }

    /// Every saved profile as the unified provider shape core code uses.
    /// Kind order is catalog order within each kind: SSH, socket, command.
    pub(crate) fn profiles(&self) -> Vec<TransportProfile> {
        self.ssh
            .iter()
            .cloned()
            .map(TransportProfile::Ssh)
            .chain(self.socket.iter().cloned().map(TransportProfile::Socket))
            .chain(self.command.iter().cloned().map(TransportProfile::Command))
            .collect()
    }

    pub(crate) fn profile_by_id(&self, id: &ProfileId) -> Option<TransportProfile> {
        self.profiles()
            .into_iter()
            .find(|profile| profile.profile_id() == id)
    }

    pub(crate) fn profile_label_exists(&self, label: &str, except: Option<&ProfileId>) -> bool {
        self.profiles()
            .iter()
            .any(|profile| profile.label() == label && Some(profile.profile_id()) != except)
    }

    fn check_new_label(&self, label: &str) -> Result<(), String> {
        // Labels stay unambiguous across endpoint kinds so `--machine <label>`
        // never has to guess. Duplicate labels within SSH profiles remain a
        // legacy possibility and are reported as ambiguous at resolve time.
        if self.profile_label_exists(label, None) {
            return Err(format!(
                "a machine named '{label}' already exists; pass --label to choose another name"
            ));
        }
        Ok(())
    }

    pub(crate) fn selected_endpoint_id(&self) -> super::ClientEndpointId {
        let Some(selected) = &self.selected_profile else {
            return super::ClientEndpointId::Local;
        };
        match self.profile_by_id(selected) {
            Some(profile) if profile.enabled() => profile.endpoint_id(),
            _ => super::ClientEndpointId::Local,
        }
    }

    fn selected_is_valid(&self, selected: &ProfileId) -> bool {
        self.profile_by_id(selected)
            .is_some_and(|profile| profile.enabled())
    }

    fn load_from_paths(catalog_path: &Path, selection_path: &Path) -> Result<Self, String> {
        let mut catalog = Self::load_from_path(catalog_path)?;
        match load_selection_from_path(selection_path) {
            Ok(Some(selection)) => {
                let valid = selection
                    .selected_profile
                    .as_ref()
                    .is_none_or(|selected| catalog.selected_is_valid(selected));
                if valid {
                    catalog.selected_profile = selection.selected_profile;
                } else {
                    tracing::warn!(
                        path = %selection_path.display(),
                        "saved endpoint selection is absent or disabled; using Local"
                    );
                }
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %selection_path.display(),
                    "saved endpoint selection is unavailable; using Local"
                );
            }
        }
        Ok(catalog)
    }

    pub(crate) fn store_profiles(&self) -> Result<(), String> {
        self.store_to_path(&catalog_path())
    }

    pub(crate) fn store_selection(&self) -> Result<(), String> {
        self.store_selection_to_path(&selection_path())
    }

    fn store_selection_to_path(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let content = serde_json::to_vec_pretty(&EndpointSelection {
            version: SELECTION_VERSION,
            selected_profile: self.selected_profile.clone(),
        })
        .map_err(|error| format!("failed to encode endpoint selection: {error}"))?;
        store_private_json(path, &content, "endpoint selection")
    }

    pub(crate) fn add_ssh(
        &mut self,
        label: impl Into<String>,
        target: impl Into<String>,
        session: impl Into<String>,
    ) -> Result<ProfileId, String> {
        if self.ssh.len() >= MAX_PROFILES {
            return Err(format!("at most {MAX_PROFILES} SSH endpoints can be saved"));
        }
        let profile = SavedSshEndpoint::new(label, target, session)?;
        if self
            .profiles()
            .iter()
            .any(|existing| existing.kind() != "ssh" && existing.label() == profile.label)
        {
            return Err(format!(
                "a machine named '{}' already exists; pass --label to choose another name",
                profile.label
            ));
        }
        let id = profile.id.clone();
        self.ssh.push(profile);
        Ok(id)
    }

    pub(crate) fn add_socket(
        &mut self,
        label: impl Into<String>,
        path: &str,
    ) -> Result<ProfileId, String> {
        if self.socket.len() >= MAX_PROFILES {
            return Err(format!(
                "at most {MAX_PROFILES} socket endpoints can be saved"
            ));
        }
        let profile = SavedSocketEndpoint::new(label, path)?;
        self.check_new_label(&profile.label)?;
        let id = profile.id.clone();
        self.socket.push(profile);
        Ok(id)
    }

    pub(crate) fn add_command(
        &mut self,
        label: impl Into<String>,
        command: Vec<String>,
    ) -> Result<ProfileId, String> {
        if self.command.len() >= MAX_PROFILES {
            return Err(format!(
                "at most {MAX_PROFILES} command endpoints can be saved"
            ));
        }
        let profile = SavedCommandEndpoint::new(label, command)?;
        self.check_new_label(&profile.label)?;
        let id = profile.id.clone();
        self.command.push(profile);
        Ok(id)
    }

    pub(crate) fn rename_profile(
        &mut self,
        id: &ProfileId,
        label: impl Into<String>,
    ) -> Result<bool, String> {
        let label = label.into();
        // Renaming may not create a cross-kind duplicate; legacy duplicate
        // labels within SSH profiles remain possible and ambiguous at
        // resolve time, preserving existing SSH behaviour.
        let renaming_kind = self.profile_by_id(id).map(|profile| profile.kind());
        let collides = self.profiles().iter().any(|profile| {
            profile.profile_id() != id
                && profile.label() == label
                && (renaming_kind != Some("ssh") || profile.kind() != "ssh")
        });
        if collides {
            return Err(format!(
                "a machine named '{label}' already exists; pass --label to choose another name"
            ));
        }
        if let Some(index) = self.ssh.iter().position(|profile| &profile.id == id) {
            let mut renamed = self.ssh[index].clone();
            renamed.label = label;
            renamed.validate()?;
            self.ssh[index] = renamed;
            return Ok(true);
        }
        if let Some(index) = self.socket.iter().position(|profile| &profile.id == id) {
            let mut renamed = self.socket[index].clone();
            renamed.label = label;
            renamed.validate()?;
            self.socket[index] = renamed;
            return Ok(true);
        }
        if let Some(index) = self.command.iter().position(|profile| &profile.id == id) {
            let mut renamed = self.command[index].clone();
            renamed.label = label;
            renamed.validate()?;
            self.command[index] = renamed;
            return Ok(true);
        }
        Ok(false)
    }

    pub(crate) fn remove_profile(&mut self, id: &ProfileId) -> bool {
        let previous_len = self.ssh.len() + self.socket.len() + self.command.len();
        self.ssh.retain(|profile| &profile.id != id);
        self.socket.retain(|profile| &profile.id != id);
        self.command.retain(|profile| &profile.id != id);
        if self.selected_profile.as_ref() == Some(id) {
            self.selected_profile = None;
        }
        self.ssh.len() + self.socket.len() + self.command.len() != previous_len
    }

    pub(crate) fn select_local(&mut self) {
        self.selected_profile = None;
    }

    pub(crate) fn select_endpoint(&mut self, endpoint_id: &super::ClientEndpointId) -> bool {
        match endpoint_id {
            super::ClientEndpointId::Local => {
                self.select_local();
                true
            }
            super::ClientEndpointId::Ssh(profile_id)
            | super::ClientEndpointId::Socket(profile_id)
            | super::ClientEndpointId::Command(profile_id) => self.select_profile(profile_id),
        }
    }

    pub(crate) fn select_profile(&mut self, id: &ProfileId) -> bool {
        if !self.selected_is_valid(id) {
            return false;
        }
        self.selected_profile = Some(id.clone());
        true
    }

    pub(crate) fn has_enabled_remote(&self) -> bool {
        self.profiles().iter().any(|profile| profile.enabled())
    }

    pub(crate) fn contains_enabled_target_session(&self, target: &str, session: &str) -> bool {
        self.ssh.iter().any(|profile| {
            profile.enabled && profile.target == target && profile.session == session
        })
    }

    pub(crate) fn set_enabled(&mut self, id: &ProfileId, enabled: bool) -> bool {
        let found = if let Some(profile) = self.ssh.iter_mut().find(|profile| &profile.id == id) {
            profile.enabled = enabled;
            true
        } else if let Some(profile) = self.socket.iter_mut().find(|profile| &profile.id == id) {
            profile.enabled = enabled;
            true
        } else if let Some(profile) = self.command.iter_mut().find(|profile| &profile.id == id) {
            profile.enabled = enabled;
            true
        } else {
            false
        };
        if found && !enabled && self.selected_profile.as_ref() == Some(id) {
            self.selected_profile = None;
        }
        found
    }

    fn validate(&self) -> Result<(), String> {
        if self.version != CATALOG_VERSION {
            return Err(format!(
                "unsupported endpoint catalog version {}; expected {CATALOG_VERSION}",
                self.version
            ));
        }
        if self.ssh.len() > MAX_PROFILES
            || self.socket.len() > MAX_PROFILES
            || self.command.len() > MAX_PROFILES
        {
            return Err(format!(
                "endpoint catalog contains more than {MAX_PROFILES} profiles of one kind"
            ));
        }
        let mut ids = HashSet::new();
        for profile in &self.ssh {
            profile.validate()?;
            if !ids.insert(profile.id.clone()) {
                return Err(format!("duplicate endpoint profile id {}", profile.id));
            }
        }
        for profile in &self.socket {
            profile.validate()?;
            if !ids.insert(profile.id.clone()) {
                return Err(format!("duplicate endpoint profile id {}", profile.id));
            }
            if self.profiles().iter().any(|existing| {
                existing.profile_id() != &profile.id && existing.label() == profile.label
            }) {
                return Err(format!(
                    "duplicate machine label '{}' across endpoint kinds",
                    profile.label
                ));
            }
        }
        for profile in &self.command {
            profile.validate()?;
            if !ids.insert(profile.id.clone()) {
                return Err(format!("duplicate endpoint profile id {}", profile.id));
            }
            if self.profiles().iter().any(|existing| {
                existing.profile_id() != &profile.id && existing.label() == profile.label
            }) {
                return Err(format!(
                    "duplicate machine label '{}' across endpoint kinds",
                    profile.label
                ));
            }
        }
        if self
            .selected_profile
            .as_ref()
            .is_some_and(|selected| !self.selected_is_valid(selected))
        {
            return Err("selected endpoint is absent or disabled in the catalog".into());
        }
        Ok(())
    }

    fn load_from_path(path: &Path) -> Result<Self, String> {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => {
                return Err(format!(
                    "failed to open endpoint catalog {}: {error}",
                    path.display()
                ))
            }
        };
        let metadata = file
            .metadata()
            .map_err(|error| format!("failed to inspect endpoint catalog: {error}"))?;
        if metadata.len() > MAX_CATALOG_BYTES {
            return Err("endpoint catalog exceeds the storage limit".into());
        }
        let mut content = String::new();
        file.take(MAX_CATALOG_BYTES + 1)
            .read_to_string(&mut content)
            .map_err(|error| format!("failed to read endpoint catalog: {error}"))?;
        if content.len() as u64 > MAX_CATALOG_BYTES {
            return Err("endpoint catalog exceeds the storage limit".into());
        }
        let catalog: Self = serde_json::from_str(&content)
            .map_err(|error| format!("stored endpoint catalog is invalid: {error}"))?;
        catalog.validate()?;
        Ok(catalog)
    }

    fn store_to_path(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let content = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("failed to encode endpoint catalog: {error}"))?;
        store_private_json(path, &content, "endpoint catalog")
    }
}

fn load_selection_from_path(path: &Path) -> Result<Option<EndpointSelection>, String> {
    let content = match std::fs::read(path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("failed to read endpoint selection: {error}")),
    };
    if content.len() as u64 > MAX_CATALOG_BYTES {
        return Err("endpoint selection exceeds the storage limit".into());
    }
    let selection: EndpointSelection = serde_json::from_slice(&content)
        .map_err(|error| format!("stored endpoint selection is invalid: {error}"))?;
    if selection.version != SELECTION_VERSION {
        return Err(format!(
            "unsupported endpoint selection version {}; expected {SELECTION_VERSION}",
            selection.version
        ));
    }
    Ok(Some(selection))
}

pub(super) fn store_private_json(
    path: &Path,
    content: &[u8],
    description: &str,
) -> Result<(), String> {
    if content.len() as u64 > MAX_CATALOG_BYTES {
        return Err(format!("{description} exceeds the storage limit"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid {description} path: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("failed to create {description} directory: {error}"))?;
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!(
                "refusing to replace {description} through a non-file path"
            ));
        }
    }

    let sequence = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(".endpoints-{}-{sequence}.tmp", std::process::id()));
    let mut temp = crate::platform::create_private_state_file(&temp_path)
        .map_err(|error| format!("failed to create {description}: {error}"))?;
    if let Err(error) = temp.write_all(content).and_then(|()| temp.sync_all()) {
        drop(temp);
        let _ = std::fs::remove_file(&temp_path);
        return Err(format!("failed to write {description}: {error}"));
    }
    drop(temp);
    if let Err(error) = crate::platform::replace_file(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(format!("failed to activate {description}: {error}"));
    }
    crate::platform::sync_parent_directory(parent)
        .map_err(|error| format!("failed to persist {description} directory: {error}"))
}

pub(crate) fn catalog_path() -> PathBuf {
    crate::config::state_dir()
        .join("client")
        .join("endpoints.json")
}

fn selection_path() -> PathBuf {
    crate::config::state_dir()
        .join("client")
        .join("endpoint-selection.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "herdr-endpoint-catalog-{}-{name}",
                std::process::id()
            ))
            .join("endpoints.json")
    }

    #[test]
    fn catalog_roundtrip_persists_profiles_without_secret_fields() {
        let path = path("roundtrip");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let mut catalog = EndpointCatalog::default();
        let id = catalog
            .add_ssh("Build", "ssh://dev@build.example:2222", "agents")
            .unwrap();
        assert!(catalog.select_profile(&id));
        catalog.store_to_path(&path).unwrap();

        let encoded = std::fs::read_to_string(&path).unwrap();
        assert!(!encoded.contains("password"));
        assert!(!encoded.contains("private_key"));
        assert!(!encoded.contains("control_socket"));
        let loaded = EndpointCatalog::load_from_path(&path).unwrap();
        assert_eq!(loaded, catalog);
        assert_eq!(loaded.ssh[0].id, id);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn duplicate_target_and_session_profiles_keep_distinct_opaque_ids() {
        let mut catalog = EndpointCatalog::default();
        let first = catalog.add_ssh("One", "build", "default").unwrap();
        let second = catalog.add_ssh("Two", "build", "default").unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn catalog_rejects_passwords_embedded_in_ssh_targets() {
        let mut catalog = EndpointCatalog::default();
        assert!(catalog
            .add_ssh("Build", "ssh://dev:secret@build.example", "default")
            .unwrap_err()
            .contains("must not contain a password"));
        assert!(catalog
            .add_ssh("Build", "dev:secret@build.example", "default")
            .is_err());
        assert!(catalog
            .add_ssh("Build", "ssh://dev@[::1]:2222", "default")
            .is_ok());
    }

    #[test]
    fn interactive_bootstrap_matches_only_enabled_target_and_session() {
        let mut catalog = EndpointCatalog::default();
        let id = catalog.add_ssh("Build", "build", "agents").unwrap();
        assert!(catalog.contains_enabled_target_session("build", "agents"));
        assert!(!catalog.contains_enabled_target_session("build", "default"));
        assert!(catalog.set_enabled(&id, false));
        assert!(!catalog.contains_enabled_target_session("build", "agents"));
    }

    #[test]
    fn rename_changes_only_the_machine_label() {
        let mut catalog = EndpointCatalog::default();
        let id = catalog.add_ssh("Old", "build", "agents").unwrap();
        let original = catalog.ssh[0].clone();

        assert!(catalog.rename_profile(&id, "New").unwrap());
        assert_eq!(catalog.ssh[0].label, "New");
        assert_eq!(catalog.ssh[0].id, original.id);
        assert_eq!(catalog.ssh[0].target, original.target);
        assert_eq!(catalog.ssh[0].session, original.session);
        assert!(catalog.rename_profile(&id, "\n").is_err());
        assert_eq!(catalog.ssh[0].label, "New");
    }

    #[test]
    fn command_profiles_roundtrip_and_collide_across_kinds() {
        let path = path("command-roundtrip");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let mut catalog = EndpointCatalog::default();
        catalog.add_ssh("phone", "phone-ts", "default").unwrap();
        catalog
            .add_socket("muse", "/tmp/herdr-muse/herdr.sock")
            .unwrap();
        let id = catalog
            .add_command(
                "bridge",
                vec![
                    "socat".into(),
                    "-".into(),
                    "UNIX-CONNECT:/tmp/x.sock".into(),
                ],
            )
            .unwrap();
        // Labels stay unique across all three kinds.
        assert!(catalog.add_command("phone", vec!["true".into()]).is_err());
        assert!(catalog.add_socket("bridge", "/tmp/y.sock").is_err());
        assert!(catalog.rename_profile(&id, "muse").is_err());
        assert!(catalog.select_profile(&id));
        catalog.store_to_path(&path).unwrap();
        let loaded = EndpointCatalog::load_from_path(&path).unwrap();
        assert_eq!(loaded, catalog);
        assert_eq!(loaded.command[0].command.len(), 3);
        assert_eq!(
            loaded.selected_endpoint_id(),
            super::super::ClientEndpointId::Command(id.clone())
        );
        // Invalid command configs are rejected.
        assert!(catalog.add_command("empty", vec![]).is_err());
        assert!(catalog.add_command("ctrl", vec!["echo\n".into()]).is_err());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn removal_and_disable_return_selection_to_local() {
        let mut catalog = EndpointCatalog::default();
        let first = catalog.add_ssh("One", "one", "default").unwrap();
        assert!(catalog.select_profile(&first));
        assert!(catalog.set_enabled(&first, false));
        assert_eq!(catalog.selected_profile, None);

        assert!(catalog.set_enabled(&first, true));
        assert!(catalog.select_profile(&first));
        assert!(catalog.remove_profile(&first));
        assert_eq!(catalog.selected_profile, None);
    }

    #[test]
    fn catalog_rejects_unknown_fields_instead_of_retaining_possible_secrets() {
        let path = path("unknown-field");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{
              "version": 1,
              "ssh": [{
                "id": "0123456789abcdef0123456789abcdef",
                "label": "Build",
                "target": "build",
                "session": "default",
                "enabled": true,
                "password": "must-not-be-accepted"
              }]
            }"#,
        )
        .unwrap();
        assert!(EndpointCatalog::load_from_path(&path)
            .unwrap_err()
            .contains("unknown field"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn storing_selection_does_not_rewrite_profile_membership() {
        let catalog_path = path("separate-selection");
        let selection_path = catalog_path.with_file_name("selection.json");
        let _ = std::fs::remove_dir_all(catalog_path.parent().unwrap());
        let mut catalog = EndpointCatalog::default();
        let id = catalog.add_ssh("Build", "build", "agents").unwrap();
        catalog.store_to_path(&catalog_path).unwrap();
        let profiles_before = std::fs::read(&catalog_path).unwrap();

        assert!(catalog.select_profile(&id));
        catalog.store_selection_to_path(&selection_path).unwrap();

        assert_eq!(std::fs::read(&catalog_path).unwrap(), profiles_before);
        assert_eq!(
            load_selection_from_path(&selection_path)
                .unwrap()
                .unwrap()
                .selected_profile,
            Some(id)
        );
        std::fs::remove_dir_all(catalog_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn malformed_selection_does_not_discard_saved_profiles() {
        let catalog_path = path("malformed-selection");
        let selection_path = catalog_path.with_file_name("selection.json");
        let _ = std::fs::remove_dir_all(catalog_path.parent().unwrap());
        let mut catalog = EndpointCatalog::default();
        let id = catalog.add_ssh("Build", "build", "agents").unwrap();
        catalog.store_to_path(&catalog_path).unwrap();
        std::fs::write(&selection_path, b"not json").unwrap();

        let loaded = EndpointCatalog::load_from_paths(&catalog_path, &selection_path).unwrap();
        assert_eq!(loaded.ssh.len(), 1);
        assert_eq!(loaded.ssh[0].id, id);
        assert_eq!(loaded.selected_profile, None);
        std::fs::remove_dir_all(catalog_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn absent_selected_profile_falls_back_without_discarding_catalog() {
        let catalog_path = path("absent-selection");
        let selection_path = catalog_path.with_file_name("selection.json");
        let _ = std::fs::remove_dir_all(catalog_path.parent().unwrap());
        let mut catalog = EndpointCatalog::default();
        let saved = catalog.add_ssh("Build", "build", "agents").unwrap();
        catalog.store_to_path(&catalog_path).unwrap();
        let missing = ProfileId::parse("fedcba9876543210fedcba9876543210").unwrap();
        store_private_json(
            &selection_path,
            &serde_json::to_vec(&EndpointSelection {
                version: SELECTION_VERSION,
                selected_profile: Some(missing),
            })
            .unwrap(),
            "endpoint selection",
        )
        .unwrap();

        let loaded = EndpointCatalog::load_from_paths(&catalog_path, &selection_path).unwrap();
        assert_eq!(loaded.ssh[0].id, saved);
        assert_eq!(loaded.selected_profile, None);
        std::fs::remove_dir_all(catalog_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn invalid_or_missing_selected_profile_is_rejected() {
        let catalog = EndpointCatalog {
            selected_profile: Some(ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap()),
            ..EndpointCatalog::default()
        };
        assert!(catalog.validate().is_err());
    }

    #[test]
    fn socket_profiles_roundtrip_next_to_ssh_profiles() {
        let path = path("socket-roundtrip");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let mut catalog = EndpointCatalog::default();
        catalog.add_ssh("Build", "build", "agents").unwrap();
        let socket_id = catalog
            .add_socket("muse", "/home/example/.config/herdr-muse/herdr.sock")
            .unwrap();
        assert!(catalog.select_profile(&socket_id));
        assert_eq!(
            catalog.selected_endpoint_id(),
            super::super::ClientEndpointId::Socket(socket_id.clone())
        );
        assert!(!catalog.selected_endpoint_id().is_local());
        catalog.store_to_path(&path).unwrap();

        let loaded = EndpointCatalog::load_from_path(&path).unwrap();
        assert_eq!(loaded, catalog);
        assert_eq!(
            loaded.socket[0].client_socket_path(),
            PathBuf::from("/home/example/.config/herdr-muse/herdr-client.sock")
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn old_ssh_only_catalog_loads_without_socket_field() {
        let path = path("old-ssh-only");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{
              "version": 1,
              "ssh": [{
                "id": "0123456789abcdef0123456789abcdef",
                "label": "Build",
                "target": "build",
                "session": "default",
                "enabled": true
              }]
            }"#,
        )
        .unwrap();
        let loaded = EndpointCatalog::load_from_path(&path).unwrap();
        assert_eq!(loaded.ssh.len(), 1);
        assert!(loaded.socket.is_empty());
        // Storing an SSH-only catalog does not add an empty socket field.
        loaded.store_to_path(&path).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("socket"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn socket_path_normalization_expands_home_and_rejects_control_characters() {
        let home = std::env::var_os("HOME").expect("HOME set in test environment");
        assert_eq!(
            normalize_socket_path("~/.config/herdr-muse/herdr.sock").unwrap(),
            PathBuf::from(home).join(".config/herdr-muse/herdr.sock")
        );
        let relative = normalize_socket_path("herdr.sock").unwrap();
        assert!(relative.is_absolute());
        assert!(relative.ends_with("herdr.sock"));
        assert!(normalize_socket_path("/tmp/herdr\u{7}.sock").is_err());
        assert!(normalize_socket_path("").is_err());
    }

    #[test]
    fn labels_cannot_collide_across_endpoint_kinds() {
        let mut catalog = EndpointCatalog::default();
        catalog.add_ssh("muse", "build", "default").unwrap();
        assert!(catalog
            .add_socket("muse", "/tmp/herdr-muse/herdr.sock")
            .is_err());

        let mut catalog = EndpointCatalog::default();
        let socket_id = catalog
            .add_socket("muse", "/tmp/herdr-muse/herdr.sock")
            .unwrap();
        assert!(catalog.add_ssh("muse", "build", "default").is_err());
        assert!(catalog.add_socket("muse", "/tmp/other/herdr.sock").is_err());
        let ssh_id = catalog.add_ssh("build", "build", "default").unwrap();
        assert!(catalog.rename_profile(&ssh_id, "muse").is_err());
        assert!(catalog.rename_profile(&socket_id, "build").is_err());
        assert!(catalog.rename_profile(&socket_id, "muse").unwrap());
    }

    #[test]
    fn socket_selection_removal_and_disable_return_to_local() {
        let mut catalog = EndpointCatalog::default();
        let id = catalog
            .add_socket("muse", "/tmp/herdr-muse/herdr.sock")
            .unwrap();
        assert!(catalog.select_profile(&id));
        assert!(catalog.set_enabled(&id, false));
        assert_eq!(catalog.selected_profile, None);
        assert!(catalog.set_enabled(&id, true));
        assert!(catalog.select_profile(&id));
        assert!(catalog.remove_profile(&id));
        assert_eq!(catalog.selected_profile, None);
        assert!(catalog.socket.is_empty());
    }

    #[test]
    fn catalog_rejects_duplicate_ids_and_unknown_socket_fields() {
        let mut catalog = EndpointCatalog::default();
        let ssh_id = catalog.add_ssh("Build", "build", "default").unwrap();
        let mut socket = SavedSocketEndpoint::new("muse", "/tmp/herdr-muse/herdr.sock").unwrap();
        socket.id = ssh_id;
        catalog.socket.push(socket);
        assert!(catalog.validate().is_err());

        let path = path("unknown-socket-field");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{
              "version": 1,
              "socket": [{
                "id": "0123456789abcdef0123456789abcdef",
                "label": "muse",
                "path": "/tmp/herdr-muse/herdr.sock",
                "enabled": true,
                "password": "must-not-be-accepted"
              }]
            }"#,
        )
        .unwrap();
        assert!(EndpointCatalog::load_from_path(&path)
            .unwrap_err()
            .contains("unknown field"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
