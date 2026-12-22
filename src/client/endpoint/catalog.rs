use std::collections::HashSet;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::ProfileId;

const CATALOG_VERSION: u32 = 1;
const SELECTION_VERSION: u32 = 1;
const MAX_CATALOG_BYTES: u64 = 64 * 1024;
const MAX_PROFILES: usize = 64;
pub(crate) const MAX_LABEL_BYTES: usize = 128;
const MAX_SOCKET_PATH_BYTES: usize = 1024;
const MAX_PLUGIN_ID_BYTES: usize = 120;

fn validate_label(label: &str) -> Result<(), String> {
    if label.trim().is_empty() {
        return Err("machine label cannot be empty".into());
    }
    if label.len() > MAX_LABEL_BYTES || label.chars().any(char::is_control) {
        return Err(format!(
            "machine label must be at most {MAX_LABEL_BYTES} bytes and contain no control characters"
        ));
    }
    Ok(())
}

pub(crate) fn validate_plugin_id(plugin_id: &str) -> Result<(), String> {
    // Same identifier alphabet as plugin manifest ids, so an owner recorded in
    // the catalog can always name an installed plugin.
    if plugin_id.is_empty()
        || plugin_id.len() > MAX_PLUGIN_ID_BYTES
        || !plugin_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'.' | b'_' | b'-'))
    {
        return Err(format!(
            "plugin id must be at most {MAX_PLUGIN_ID_BYTES} bytes of letters, digits, '.', ':', '_' or '-'"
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

/// The one saved-machine profile kind: a socket pair served by whoever owns
/// the transport. `path` is the server's API socket; the client socket is
/// derived from it. `plugin` optionally attributes the machine to the plugin
/// that set the socket up and owns its lifecycle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedSocketEndpoint {
    pub(crate) id: ProfileId,
    pub(crate) label: String,
    pub(crate) path: PathBuf,
    pub(crate) enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) plugin: Option<String>,
}

impl SavedSocketEndpoint {
    pub(crate) fn new(
        label: impl Into<String>,
        path: &str,
        plugin: Option<String>,
    ) -> Result<Self, String> {
        let profile = Self {
            id: ProfileId::generate(),
            label: label.into(),
            path: normalize_socket_path(path)?,
            enabled: true,
            plugin,
        };
        profile.validate()?;
        Ok(profile)
    }

    pub(crate) fn client_socket_path(&self) -> PathBuf {
        crate::server::socket_paths::derive_client_socket_from_api_socket(&self.path)
    }

    fn validate(&self) -> Result<(), String> {
        ProfileId::parse(self.id.to_string())?;
        validate_label(&self.label)?;
        let path = self.path.to_string_lossy();
        if path.is_empty() || !self.path.is_absolute() {
            return Err("socket endpoint path must be an absolute path".into());
        }
        if path.len() > MAX_SOCKET_PATH_BYTES || path.chars().any(char::is_control) {
            return Err(format!(
                "socket endpoint path must be at most {MAX_SOCKET_PATH_BYTES} bytes and contain no control characters"
            ));
        }
        if let Some(plugin) = &self.plugin {
            validate_plugin_id(plugin)?;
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) socket: Vec<SavedSocketEndpoint>,
}

/// Wire shape used only while loading, so a catalog written before machines
/// became socket-only produces a clear migration error naming the SSH
/// profiles instead of an opaque unknown-field failure or silent data loss.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEndpointCatalog {
    version: u32,
    #[serde(default)]
    selected_profile: Option<ProfileId>,
    #[serde(default)]
    ssh: Vec<RawLegacySshEndpoint>,
    #[serde(default)]
    socket: Vec<SavedSocketEndpoint>,
}

#[derive(Deserialize)]
struct RawLegacySshEndpoint {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    target: Option<String>,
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
            socket: Vec::new(),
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

    pub(crate) fn profile_label_exists(&self, label: &str, except: Option<&ProfileId>) -> bool {
        self.socket
            .iter()
            .any(|profile| profile.label == label && Some(&profile.id) != except)
    }

    fn check_new_label(&self, label: &str) -> Result<(), String> {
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
        if self
            .socket
            .iter()
            .any(|profile| &profile.id == selected && profile.enabled)
        {
            super::ClientEndpointId::Socket(selected.clone())
        } else {
            super::ClientEndpointId::Local
        }
    }

    fn selected_is_valid(&self, selected: &ProfileId) -> bool {
        self.socket
            .iter()
            .any(|profile| &profile.id == selected && profile.enabled)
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

    pub(crate) fn add_socket(
        &mut self,
        label: impl Into<String>,
        path: &str,
        plugin: Option<String>,
    ) -> Result<ProfileId, String> {
        if self.socket.len() >= MAX_PROFILES {
            return Err(format!("at most {MAX_PROFILES} machines can be saved"));
        }
        let profile = SavedSocketEndpoint::new(label, path, plugin)?;
        self.check_new_label(&profile.label)?;
        let id = profile.id.clone();
        self.socket.push(profile);
        Ok(id)
    }

    pub(crate) fn profile(&self, id: &ProfileId) -> Option<&SavedSocketEndpoint> {
        self.socket.iter().find(|profile| &profile.id == id)
    }

    pub(crate) fn rename_profile(
        &mut self,
        id: &ProfileId,
        label: impl Into<String>,
    ) -> Result<bool, String> {
        let label = label.into();
        if self.profile_label_exists(&label, Some(id)) {
            return Err(format!(
                "a machine named '{label}' already exists; pass --label to choose another name"
            ));
        }
        if let Some(index) = self.socket.iter().position(|profile| &profile.id == id) {
            let mut renamed = self.socket[index].clone();
            renamed.label = label;
            renamed.validate()?;
            self.socket[index] = renamed;
            return Ok(true);
        }
        Ok(false)
    }

    pub(crate) fn remove_profile(&mut self, id: &ProfileId) -> bool {
        let previous_len = self.socket.len();
        self.socket.retain(|profile| &profile.id != id);
        if self.selected_profile.as_ref() == Some(id) {
            self.selected_profile = None;
        }
        self.socket.len() != previous_len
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
            super::ClientEndpointId::Socket(profile_id) => self.select_profile(profile_id),
        }
    }

    pub(crate) fn select_profile(&mut self, id: &ProfileId) -> bool {
        if !self.selected_is_valid(id) {
            return false;
        }
        self.selected_profile = Some(id.clone());
        true
    }

    pub(crate) fn has_enabled_machine(&self) -> bool {
        self.socket.iter().any(|profile| profile.enabled)
    }

    pub(crate) fn set_enabled(&mut self, id: &ProfileId, enabled: bool) -> bool {
        let found = if let Some(profile) = self.socket.iter_mut().find(|profile| &profile.id == id)
        {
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
        if self.socket.len() > MAX_PROFILES {
            return Err(format!(
                "endpoint catalog contains more than {MAX_PROFILES} machines"
            ));
        }
        let mut ids = HashSet::new();
        let mut labels = HashSet::new();
        for profile in &self.socket {
            profile.validate()?;
            if !ids.insert(profile.id.clone()) {
                return Err(format!("duplicate endpoint profile id {}", profile.id));
            }
            if !labels.insert(profile.label.clone()) {
                return Err(format!("duplicate machine label '{}'", profile.label));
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
        let raw: RawEndpointCatalog = serde_json::from_str(&content)
            .map_err(|error| format!("stored endpoint catalog is invalid: {error}"))?;
        if !raw.ssh.is_empty() {
            // Migration decision: refuse to load rather than silently dropping
            // SSH profiles on the next catalog write. The file is untouched,
            // so no profile is lost; the user recreates each machine as a
            // socket machine (usually via the owning transport plugin's
            // addmachine action) and removes the legacy entries.
            let names = raw
                .ssh
                .iter()
                .map(|profile| match (&profile.label, &profile.target) {
                    (Some(label), Some(target)) => format!("'{label}' ({target})"),
                    (Some(label), None) => format!("'{label}'"),
                    (None, Some(target)) => target.clone(),
                    (None, None) => "unnamed".to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "endpoint catalog {} contains {} legacy SSH machine(s) ({names}); \
                 machines are socket-only now and SSH profiles are not loaded or deleted. \
                 Recreate each machine with `herdr machine add --socket <path>` \
                 (a transport plugin can serve the socket pair), then remove the \
                 \"ssh\" entries from the catalog file",
                path.display(),
                raw.ssh.len()
            ));
        }
        let catalog = Self {
            version: raw.version,
            selected_profile: raw.selected_profile,
            socket: raw.socket,
        };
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
    fn catalog_roundtrip_persists_socket_profiles_with_owner() {
        let path = path("roundtrip");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let mut catalog = EndpointCatalog::default();
        let id = catalog
            .add_socket(
                "nixos",
                "/home/example/.local/share/herdr/machines/nixos/herdr.sock",
                Some("example.ssh".into()),
            )
            .unwrap();
        let plain = catalog
            .add_socket("plain", "/tmp/herdr-plain/herdr.sock", None)
            .unwrap();
        assert!(catalog.select_profile(&id));
        catalog.store_to_path(&path).unwrap();

        let encoded = std::fs::read_to_string(&path).unwrap();
        assert!(encoded.contains("\"plugin\": \"example.ssh\""));
        assert!(!encoded.contains("ssh\": ["));
        let loaded = EndpointCatalog::load_from_path(&path).unwrap();
        assert_eq!(loaded, catalog);
        assert_eq!(loaded.socket[0].id, id);
        assert_eq!(loaded.socket[0].plugin.as_deref(), Some("example.ssh"));
        assert_eq!(loaded.profile(&plain).unwrap().plugin, None);
        assert_eq!(
            loaded.socket[0].client_socket_path(),
            PathBuf::from("/home/example/.local/share/herdr/machines/nixos/herdr-client.sock")
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn legacy_ssh_catalog_is_a_clear_migration_error_and_file_is_untouched() {
        let path = path("legacy-ssh");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let content = r#"{
              "version": 1,
              "ssh": [{
                "id": "0123456789abcdef0123456789abcdef",
                "label": "Build",
                "target": "build.example",
                "session": "default",
                "enabled": true
              }],
              "socket": [{
                "id": "fedcba9876543210fedcba9876543210",
                "label": "muse",
                "path": "/tmp/herdr-muse/herdr.sock",
                "enabled": true
              }]
            }"#;
        std::fs::write(&path, content).unwrap();
        let error = EndpointCatalog::load_from_path(&path).unwrap_err();
        assert!(error.contains("legacy SSH machine"), "{error}");
        assert!(error.contains("'Build' (build.example)"), "{error}");
        assert!(error.contains("machine add --socket"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn empty_legacy_ssh_array_loads_and_is_not_rewritten() {
        let path = path("empty-ssh");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"version":1,"ssh":[],"socket":[]}"#).unwrap();
        let loaded = EndpointCatalog::load_from_path(&path).unwrap();
        loaded.store_to_path(&path).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("ssh"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn labels_are_unique_and_rename_checks_collisions() {
        let mut catalog = EndpointCatalog::default();
        let first = catalog
            .add_socket("muse", "/tmp/herdr-muse/herdr.sock", None)
            .unwrap();
        assert!(catalog
            .add_socket("muse", "/tmp/other/herdr.sock", None)
            .is_err());
        let second = catalog
            .add_socket("build", "/tmp/herdr-build/herdr.sock", None)
            .unwrap();
        assert!(catalog.rename_profile(&second, "muse").is_err());
        assert!(catalog.rename_profile(&first, "muse").unwrap());
        assert!(catalog.rename_profile(&first, "renamed").unwrap());
        assert_eq!(catalog.profile(&first).unwrap().label, "renamed");
    }

    #[test]
    fn plugin_owner_is_validated() {
        let mut catalog = EndpointCatalog::default();
        assert!(catalog
            .add_socket("x", "/tmp/x/herdr.sock", Some("bad id!".into()))
            .is_err());
        assert!(catalog
            .add_socket("x", "/tmp/x/herdr.sock", Some("example.ssh".into()))
            .is_ok());
    }

    #[test]
    fn selection_removal_and_disable_return_to_local() {
        let mut catalog = EndpointCatalog::default();
        let id = catalog
            .add_socket("muse", "/tmp/herdr-muse/herdr.sock", None)
            .unwrap();
        assert!(catalog.select_profile(&id));
        assert!(catalog.set_enabled(&id, false));
        assert_eq!(catalog.selected_profile, None);
        assert!(catalog.set_enabled(&id, true));
        assert!(catalog.select_profile(&id));
        assert_eq!(
            catalog.selected_endpoint_id(),
            super::super::ClientEndpointId::Socket(id.clone())
        );
        assert!(catalog.remove_profile(&id));
        assert_eq!(catalog.selected_profile, None);
        assert!(catalog.socket.is_empty());
    }

    #[test]
    fn catalog_rejects_unknown_fields_and_duplicate_ids() {
        let path = path("unknown-field");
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

        let mut catalog = EndpointCatalog::default();
        let id = catalog
            .add_socket("one", "/tmp/one/herdr.sock", None)
            .unwrap();
        let mut duplicate = SavedSocketEndpoint::new("two", "/tmp/two/herdr.sock", None).unwrap();
        duplicate.id = id;
        catalog.socket.push(duplicate);
        assert!(catalog.validate().is_err());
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
    fn malformed_selection_does_not_discard_saved_profiles() {
        let catalog_path = path("malformed-selection");
        let selection_path = catalog_path.with_file_name("selection.json");
        let _ = std::fs::remove_dir_all(catalog_path.parent().unwrap());
        let mut catalog = EndpointCatalog::default();
        let id = catalog
            .add_socket("muse", "/tmp/herdr-muse/herdr.sock", None)
            .unwrap();
        catalog.store_to_path(&catalog_path).unwrap();
        std::fs::write(&selection_path, b"not json").unwrap();
        let loaded = EndpointCatalog::load_from_paths(&catalog_path, &selection_path).unwrap();
        assert_eq!(loaded.socket.len(), 1);
        assert_eq!(loaded.socket[0].id, id);
        assert_eq!(loaded.selected_profile, None);
        std::fs::remove_dir_all(catalog_path.parent().unwrap()).unwrap();
    }
}
