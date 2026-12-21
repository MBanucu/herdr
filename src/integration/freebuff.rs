//! Freebuff integration: the lifecycle plugin is the integration.
//!
//! Unlike the hook-based targets, Freebuff state reaches herdr through the
//! `mbanucu.freebuff-lifecycle` plugin, which consumes the lifecycle events
//! emitted by the Freebuff lifecycle variant. This target therefore reports
//! and manages that plugin's registration instead of writing hook files:
//!
//! - status is `Current` when the plugin is registered and enabled,
//!   `Outdated` (needs repair) when registered but disabled, and
//!   `NotInstalled` when absent from the plugin registry;
//! - install is a no-op when the plugin is already registered (for example
//!   linked declaratively from a Nix store path), re-enables it when
//!   disabled, and otherwise installs it from GitHub into the managed
//!   plugin installations directory, mirroring `herdr plugin install`;
//! - uninstall removes the plugin registration, like `herdr plugin
//!   uninstall`. Declarative managers (such as a NixOS module) may
//!   re-register it on their next activation.
//!
//! Install runs only from an explicit integration install action (settings
//! UI or CLI), which is the consent point; there is no separate plugin
//! install preview. As a guard, a manifest declaring build commands is
//! refused here and must go through `herdr plugin install`, which shows the
//! preview. The lifecycle plugin declares no build commands.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::schema::{InstalledPluginInfo, PluginSourceInfo, PluginSourceKind};

pub(crate) const FREEBBUFF_PLUGIN_ID: &str = "mbanucu.freebuff-lifecycle";
const FREEBBUFF_PLUGIN_OWNER: &str = "MBanucu";
const FREEBBUFF_PLUGIN_REPO: &str = "herdr-plugin-freebuff-lifecycle";
pub(crate) const FREEBBUFF_INTEGRATION_VERSION: u32 = 1;

pub(crate) fn freebuff_plugin() -> Option<InstalledPluginInfo> {
    freebuff_plugin_in(&crate::persist::plugin_registry::load())
}

fn freebuff_plugin_in(plugins: &[InstalledPluginInfo]) -> Option<InstalledPluginInfo> {
    plugins
        .iter()
        .find(|plugin| plugin.plugin_id == FREEBBUFF_PLUGIN_ID)
        .cloned()
}

pub(crate) fn freebuff_status() -> (super::IntegrationStatusKind, Option<u32>, PathBuf) {
    freebuff_status_for(freebuff_plugin().as_ref())
}

fn freebuff_status_for(
    plugin: Option<&InstalledPluginInfo>,
) -> (super::IntegrationStatusKind, Option<u32>, PathBuf) {
    match plugin {
        Some(plugin) if plugin.enabled => (
            super::IntegrationStatusKind::Current,
            Some(FREEBBUFF_INTEGRATION_VERSION),
            PathBuf::from(&plugin.manifest_path),
        ),
        Some(plugin) => (
            super::IntegrationStatusKind::Outdated,
            Some(FREEBBUFF_INTEGRATION_VERSION),
            PathBuf::from(&plugin.manifest_path),
        ),
        None => (
            super::IntegrationStatusKind::NotInstalled,
            None,
            crate::config::config_dir().join("plugins.json"),
        ),
    }
}

pub(crate) fn install_freebuff() -> io::Result<Vec<String>> {
    if let Some(plugin) = freebuff_plugin() {
        if plugin.enabled {
            return Ok(vec![format!(
                "freebuff integration already installed: plugin {} enabled at {}",
                plugin.plugin_id, plugin.plugin_root
            )]);
        }
        crate::persist::plugin_registry::update(|plugins| {
            if let Some(entry) = plugins
                .iter_mut()
                .find(|entry| entry.plugin_id == FREEBBUFF_PLUGIN_ID)
            {
                entry.enabled = true;
            }
        })?;
        return Ok(vec![format!(
            "enabled freebuff integration plugin {} at {}",
            plugin.plugin_id, plugin.plugin_root
        )]);
    }

    let plugin = install_freebuff_plugin_from_github()?;
    Ok(vec![
        format!(
            "installed freebuff integration plugin {} from {}/{}",
            plugin.plugin_id, FREEBBUFF_PLUGIN_OWNER, FREEBBUFF_PLUGIN_REPO
        ),
        format!("plugin root: {}", plugin.plugin_root),
    ])
}

pub(crate) fn uninstall_freebuff() -> io::Result<Vec<String>> {
    let (removed, _) = crate::persist::plugin_registry::update(|plugins| {
        let before = plugins.len();
        plugins.retain(|plugin| plugin.plugin_id != FREEBBUFF_PLUGIN_ID);
        before != plugins.len()
    })?;
    if removed {
        Ok(vec![
            format!("removed freebuff integration plugin {FREEBBUFF_PLUGIN_ID} registration"),
            "note: a declarative manager (such as a NixOS module) may re-register it".to_string(),
        ])
    } else {
        Ok(vec![format!(
            "no freebuff integration plugin {FREEBBUFF_PLUGIN_ID} found"
        )])
    }
}

fn install_freebuff_plugin_from_github() -> io::Result<InstalledPluginInfo> {
    let installation = crate::plugin_paths::create_managed_installation(FREEBBUFF_PLUGIN_ID)?;
    let lease = crate::plugin_installations::create_lease(&installation)?;
    let checkout = installation.join("checkout");
    let result = (|| {
        git_checkout(&checkout)?;
        let resolved_commit = git_output(&checkout, ["rev-parse", "HEAD"])?;
        let mut plugin = crate::app::load_plugin_manifest(&checkout.display().to_string(), true)
            .map_err(|(_, message)| io::Error::other(message))?;
        if plugin.plugin_id != FREEBBUFF_PLUGIN_ID {
            return Err(io::Error::other(format!(
                "freebuff integration source contains plugin {}, expected {}",
                plugin.plugin_id, FREEBBUFF_PLUGIN_ID
            )));
        }
        if !plugin.build.is_empty() {
            return Err(io::Error::other(format!(
                "freebuff integration plugin declares build commands; install it with \
                 `herdr plugin install {FREEBBUFF_PLUGIN_OWNER}/{FREEBBUFF_PLUGIN_REPO}` \
                 so the install preview is shown"
            )));
        }
        plugin.source = PluginSourceInfo {
            kind: PluginSourceKind::Github,
            owner: Some(FREEBBUFF_PLUGIN_OWNER.to_string()),
            repo: Some(FREEBBUFF_PLUGIN_REPO.to_string()),
            subdir: None,
            requested_ref: None,
            resolved_commit: Some(resolved_commit),
            managed_path: Some(checkout.display().to_string()),
            installed_unix_ms: Some(current_unix_ms()),
        };
        crate::plugin_paths::ensure_plugin_user_dirs(&plugin.plugin_id)?;
        crate::persist::plugin_registry::update(|plugins| {
            plugins.retain(|entry| entry.plugin_id != plugin.plugin_id);
            plugins.push(plugin.clone());
        })?;
        Ok::<InstalledPluginInfo, io::Error>(plugin)
    })();
    match result {
        Ok(plugin) => {
            drop(lease);
            if let Err(err) = crate::plugin_installations::cleanup() {
                tracing::warn!(%err, "freebuff integration plugin cleanup deferred");
            }
            Ok(plugin)
        }
        Err(err) => {
            drop(lease);
            let _ = crate::persist::plugin_registry::with_registry_lock(|| {
                std::fs::remove_dir_all(&installation)
            });
            Err(err)
        }
    }
}

fn git_checkout(checkout: &Path) -> io::Result<()> {
    std::fs::create_dir_all(checkout)?;
    run_git(checkout, ["init"])?;
    run_git(
        checkout,
        [
            "remote",
            "add",
            "origin",
            &format!("https://github.com/{FREEBBUFF_PLUGIN_OWNER}/{FREEBBUFF_PLUGIN_REPO}.git"),
        ],
    )?;
    run_git(checkout, ["fetch", "--depth", "1", "origin", "HEAD"])?;
    run_git(checkout, ["checkout", "--detach", "FETCH_HEAD"])?;
    Ok(())
}

fn run_git<const N: usize>(cwd: &Path, args: [&str; N]) -> io::Result<()> {
    let output = crate::noninteractive_process::command("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "git failed with status {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

fn git_output<const N: usize>(cwd: &Path, args: [&str; N]) -> io::Result<String> {
    let output = crate::noninteractive_process::command("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
    }
    Err(io::Error::other(format!(
        "git failed with status {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(enabled: bool) -> InstalledPluginInfo {
        InstalledPluginInfo {
            plugin_id: FREEBBUFF_PLUGIN_ID.to_string(),
            name: "Freebuff Lifecycle".to_string(),
            version: "0.2.0".to_string(),
            min_herdr_version: "0.7.0".to_string(),
            description: None,
            manifest_path: "/store/plugin/herdr-plugin.toml".to_string(),
            plugin_root: "/store/plugin".to_string(),
            enabled,
            platforms: None,
            build: vec![],
            startup: vec![],
            actions: vec![],
            events: vec![],
            panes: vec![],
            link_handlers: vec![],
            source: PluginSourceInfo {
                kind: PluginSourceKind::Local,
                owner: None,
                repo: None,
                subdir: None,
                requested_ref: None,
                resolved_commit: None,
                managed_path: None,
                installed_unix_ms: None,
            },
            warnings: vec![],
        }
    }

    #[test]
    fn enabled_plugin_is_current() {
        let (state, version, path) = freebuff_status_for(Some(&plugin(true)));
        assert_eq!(state, super::super::IntegrationStatusKind::Current);
        assert_eq!(version, Some(FREEBBUFF_INTEGRATION_VERSION));
        assert_eq!(path, PathBuf::from("/store/plugin/herdr-plugin.toml"));
    }

    #[test]
    fn disabled_plugin_needs_repair() {
        let (state, _, _) = freebuff_status_for(Some(&plugin(false)));
        assert_eq!(state, super::super::IntegrationStatusKind::Outdated);
    }

    #[test]
    fn missing_plugin_is_not_installed() {
        let (state, version, _) = freebuff_status_for(None);
        assert_eq!(state, super::super::IntegrationStatusKind::NotInstalled);
        assert_eq!(version, None);
        assert!(freebuff_plugin_in(&[]).is_none());
    }
}
