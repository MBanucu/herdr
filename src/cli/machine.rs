use serde::Serialize;

use crate::client::endpoint::{EndpointCatalog, ProfileId, MAX_LABEL_BYTES};

const HELP: &str = "Usage:
  herdr machine list [--json]
  herdr machine status [<label-or-id>] [--json]
  herdr machine reconnect <label-or-id>
  herdr machine add --socket <api-socket-path> [--label <label>] [--plugin <plugin-id>]
  herdr machine rename <label-or-id> --label <label>
  herdr machine remove <label-or-id>
  herdr machine enable <label-or-id>
  herdr machine disable <label-or-id>

Machines are socket-only: adding a machine saves the path of a server API
socket, for example one served by a transport plugin or forwarded from
another machine. The socket does not need to exist yet, and open clients
reconnect when it appears. Herdr does not create or manage the transport
itself; --plugin attributes the machine to the plugin that owns it, so the
core can ask that plugin for health and notify it on disable/remove.
Changes apply automatically to open local Herdr clients.
Removing or disabling a machine leaves the server behind its socket running.";

#[derive(Serialize)]
struct MachineListRow<'a> {
    id: &'a str,
    label: &'a str,
    kind: &'static str,
    target: String,
    plugin: Option<&'a str>,
    enabled: bool,
    selected: bool,
}

pub(super) fn run_machine_command(args: &[String]) -> std::io::Result<i32> {
    match args.first().map(String::as_str) {
        Some("list") => list(&args[1..]),
        Some("status") => status(&args[1..]),
        Some("reconnect") => reconnect(&args[1..]),
        Some("add") => add(&args[1..]),
        Some("rename") => rename(&args[1..]),
        Some("remove") => remove(&args[1..]),
        Some("enable") => set_enabled(&args[1..], true),
        Some("disable") => set_enabled(&args[1..], false),
        Some("help" | "--help" | "-h") => {
            println!("{HELP}");
            Ok(0)
        }
        _ => {
            eprintln!("{HELP}");
            Ok(2)
        }
    }
}

fn list(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            eprintln!("usage: herdr machine list [--json]");
            return Ok(2);
        }
    };
    let catalog = load_catalog()?;
    let rows = catalog
        .socket
        .iter()
        .map(|profile| MachineListRow {
            id: profile.id.as_str(),
            label: &profile.label,
            kind: "socket",
            target: profile.path.display().to_string(),
            plugin: profile.plugin.as_deref(),
            enabled: profile.enabled,
            selected: catalog.selected_profile.as_ref() == Some(&profile.id),
        })
        .collect::<Vec<_>>();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(std::io::Error::other)?
        );
        return Ok(0);
    }
    if rows.is_empty() {
        println!("No saved machines.");
        return Ok(0);
    }
    print_table(
        &["ID", "LABEL", "SOCKET", "PLUGIN", "STATE"],
        &rows
            .iter()
            .map(|row| {
                vec![
                    row.id.to_owned(),
                    row.label.to_owned(),
                    row.target.clone(),
                    row.plugin.unwrap_or("-").to_owned(),
                    if row.enabled { "enabled" } else { "disabled" }.to_owned(),
                ]
            })
            .collect::<Vec<_>>(),
    );
    Ok(0)
}

/// Prints rows as a plain aligned table: a header line, then one line per
/// row, with each column padded to its widest cell and separated by two
/// spaces. The last column is not padded, so lines carry no trailing
/// whitespace. Scripted consumers should use `--json` instead.
fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    for line in format_table(headers, rows) {
        println!("{line}");
    }
}

fn format_table(headers: &[&str], rows: &[Vec<String>]) -> Vec<String> {
    let widths = headers
        .iter()
        .enumerate()
        .map(|(column, header)| {
            rows.iter()
                .map(|row| row[column].chars().count())
                .max()
                .unwrap_or(0)
                .max(header.chars().count())
        })
        .collect::<Vec<_>>();
    let render = |cells: &[String]| {
        cells
            .iter()
            .enumerate()
            .map(|(column, cell)| {
                if column + 1 == cells.len() {
                    cell.clone()
                } else {
                    format!("{cell:<width$}", width = widths[column])
                }
            })
            .collect::<Vec<_>>()
            .join("  ")
    };
    let mut lines = vec![render(
        &headers
            .iter()
            .map(|header| header.to_string())
            .collect::<Vec<_>>(),
    )];
    lines.extend(rows.iter().map(|row| render(row)));
    lines
}

#[derive(Serialize)]
struct MachineStatusRow {
    id: String,
    label: String,
    plugin: Option<String>,
    status: &'static str,
    error: Option<String>,
}

fn status(args: &[String]) -> std::io::Result<i32> {
    let mut json = false;
    let mut selector = None;
    for arg in args {
        if arg == "--json" && !json {
            json = true;
        } else if !arg.starts_with('-') && selector.is_none() {
            selector = Some(arg.as_str());
        } else {
            eprintln!("usage: herdr machine status [<label-or-id>] [--json]");
            return Ok(2);
        }
    }
    let catalog = load_catalog()?;
    let profiles = match selector {
        Some(selector) => match super::target::resolve_machine_any(&catalog, selector) {
            Ok(profile) => vec![profile],
            Err(error) => {
                eprintln!("{error}");
                return Ok(2);
            }
        },
        None => catalog.socket.clone(),
    };
    let rows = profiles
        .into_iter()
        .map(|profile| {
            let (status, error) = if !profile.enabled {
                ("disabled", None)
            } else {
                match check_socket_machine(&profile) {
                    Ok(()) => ("reachable", None),
                    Err(error) => {
                        // Surface the owning plugin's health answer next to
                        // the raw connection error, when it has one.
                        let error = match crate::client::endpoint::invoke_machine_hook(
                            &profile,
                            crate::client::endpoint::MachineHook::Health,
                            "unreachable",
                            Some(&error),
                        ) {
                            Ok(Some(answer)) => format!(
                                "{error} — {}: {answer}",
                                profile.plugin.as_deref().unwrap_or("owner")
                            ),
                            Ok(None) => error,
                            Err(hook_error) => format!("{error} — {hook_error}"),
                        };
                        ("error", Some(error))
                    }
                }
            };
            MachineStatusRow {
                id: profile.id.as_str().to_owned(),
                label: profile.label.clone(),
                plugin: profile.plugin.clone(),
                status,
                error,
            }
        })
        .collect::<Vec<_>>();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(std::io::Error::other)?
        );
    } else if rows.is_empty() {
        println!("No saved machines.");
    } else {
        let lines = format_table(
            &["ID", "LABEL", "PLUGIN", "STATUS"],
            &rows
                .iter()
                .map(|row| {
                    vec![
                        row.id.clone(),
                        row.label.clone(),
                        row.plugin.clone().unwrap_or_else(|| "-".into()),
                        row.status.to_owned(),
                    ]
                })
                .collect::<Vec<_>>(),
        );
        println!("{}", lines[0]);
        for (row, line) in rows.iter().zip(&lines[1..]) {
            println!("{line}");
            if let Some(error) = &row.error {
                println!("  {}", error.escape_debug());
            }
        }
    }
    Ok(i32::from(rows.iter().any(|row| row.error.is_some())))
}

fn check_socket_machine(
    profile: &crate::client::endpoint::SavedSocketEndpoint,
) -> Result<(), String> {
    let client = crate::api::client::ApiClient::for_target(
        crate::api::client::ConnectionTarget::SocketPath(profile.path.clone()),
    );
    client
        .status_with_timeout(std::time::Duration::from_secs(5))
        .map(|_| ())
        .map_err(|error| {
            format!(
                "socket machine '{}' is unavailable at {}: {error}",
                profile.label,
                profile.path.display()
            )
        })
}

fn reconnect(args: &[String]) -> std::io::Result<i32> {
    let [selector] = args else {
        eprintln!("usage: herdr machine reconnect <label-or-id>");
        return Ok(2);
    };
    let catalog = load_catalog()?;
    let profile = match super::target::resolve_machine(&catalog, selector) {
        Ok(profile) => profile,
        Err(error) => {
            eprintln!("{error}");
            return Ok(2);
        }
    };
    // Nothing to authenticate in core: the socket either answers or its
    // owner has not restored it yet, and open clients keep retrying.
    match check_socket_machine(&profile) {
        Ok(()) => {
            println!(
                "Machine {} is reachable. Open Herdr clients retry within 30 seconds.",
                profile.id
            );
            Ok(0)
        }
        Err(error) => {
            eprintln!("{error}. Open Herdr clients keep retrying.");
            Ok(1)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct AddArgs {
    socket: String,
    label: Option<String>,
    plugin: Option<String>,
}

fn parse_add_args(args: &[String]) -> Result<AddArgs, String> {
    let usage = "usage: herdr machine add --socket <api-socket-path> [--label <label>] [--plugin <plugin-id>]";
    let args = super::expand_equals_args(args, &["--label", "--socket", "--plugin"]);
    let mut socket = None;
    let mut label = None;
    let mut plugin = None;
    let mut index = 0;
    while index < args.len() {
        let name = args[index].as_str();
        if !matches!(name, "--label" | "--socket" | "--plugin") {
            return Err(format!(
                "machines are socket-only; unknown machine add argument: {name}\n{usage}"
            ));
        }
        let Some(value) = args.get(index + 1) else {
            return Err(format!("missing value for {name}"));
        };
        let slot = match name {
            "--label" => &mut label,
            "--socket" => &mut socket,
            _ => &mut plugin,
        };
        if slot.is_some() {
            return Err(format!("{name} can only be specified once"));
        }
        *slot = Some(value.clone());
        index += 2;
    }
    let Some(socket) = socket else {
        return Err(usage.to_owned());
    };
    Ok(AddArgs {
        socket,
        label,
        plugin,
    })
}

fn check_default_label(catalog: &EndpointCatalog, label: &str) -> Result<(), String> {
    if label.len() > MAX_LABEL_BYTES {
        return Err(format!(
            "default machine name '{label}' is longer than {MAX_LABEL_BYTES} bytes; pass --label to choose a name"
        ));
    }
    if catalog.profile_label_exists(label, None) {
        return Err(format!(
            "a machine named '{label}' already exists; pass --label to choose another name"
        ));
    }
    Ok(())
}

/// Names a socket machine after the directory holding its API socket, so
/// `~/.config/herdr-muse/herdr.sock` becomes `muse`.
fn default_socket_label(path: &str) -> String {
    let normalized = crate::client::endpoint::normalize_socket_path(path)
        .unwrap_or_else(|_| std::path::PathBuf::from(path));
    let parent_name = normalized
        .parent()
        .and_then(|parent| parent.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty());
    match parent_name {
        Some(name) => name
            .strip_prefix("herdr-")
            .map(str::to_owned)
            .filter(|name| !name.is_empty())
            .unwrap_or(name),
        None => "socket".to_owned(),
    }
}

fn add(args: &[String]) -> std::io::Result<i32> {
    let AddArgs {
        socket,
        label,
        plugin,
    } = match parse_add_args(args) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("{error}");
            return Ok(2);
        }
    };
    let label_is_default = label.is_none();
    let label = label.unwrap_or_else(|| default_socket_label(&socket));
    let mut catalog = load_catalog()?;
    if label_is_default {
        if let Err(error) = check_default_label(&catalog, &label) {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    let id = match catalog.add_socket(label, &socket, plugin) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    };
    let stored_path = catalog
        .profile(&id)
        .map(|profile| profile.path.display().to_string())
        .unwrap_or_else(|| socket.clone());
    store_catalog(&catalog)?;
    println!("Saved socket machine {id} at {stored_path}.");
    println!("Open Herdr clients connect automatically when the socket is available.");
    Ok(0)
}

fn resolve_selector(
    catalog: &EndpointCatalog,
    selector: &str,
) -> Result<crate::client::endpoint::SavedSocketEndpoint, i32> {
    super::target::resolve_machine_any(catalog, selector).map_err(|error| {
        eprintln!("{error}");
        2
    })
}

fn rename(args: &[String]) -> std::io::Result<i32> {
    let args = super::expand_equals_args(args, &["--label"]);
    let [selector, flag, label] = args.as_slice() else {
        eprintln!("usage: herdr machine rename <label-or-id> --label <label>");
        return Ok(2);
    };
    if flag != "--label" {
        eprintln!("usage: herdr machine rename <label-or-id> --label <label>");
        return Ok(2);
    }
    let mut catalog = load_catalog()?;
    let profile = match resolve_selector(&catalog, selector) {
        Ok(profile) => profile,
        Err(code) => return Ok(code),
    };
    match catalog.rename_profile(&profile.id, label) {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("machine profile {} was not found", profile.id);
            return Ok(1);
        }
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    store_catalog(&catalog)?;
    println!("Renamed machine {}.", profile.id);
    Ok(0)
}

fn remove(args: &[String]) -> std::io::Result<i32> {
    let [selector] = args else {
        eprintln!("usage: herdr machine remove <label-or-id>");
        return Ok(2);
    };
    let mut catalog = load_catalog()?;
    let profile = match resolve_selector(&catalog, selector) {
        Ok(profile) => profile,
        Err(code) => return Ok(code),
    };
    let previous_selection = catalog.selected_profile.clone();
    if !catalog.remove_profile(&profile.id) {
        eprintln!("machine profile {} was not found", profile.id);
        return Ok(1);
    }
    store_catalog(&catalog)?;
    if catalog.selected_profile != previous_selection {
        catalog.store_selection().map_err(std::io::Error::other)?;
    }
    // Courtesy notification: removal already succeeded and never depends on
    // the owning plugin cooperating.
    crate::client::endpoint::notify_machine_teardown(&profile, "remove");
    println!("Removed machine {}.", profile.id);
    Ok(0)
}

fn set_enabled(args: &[String], enabled: bool) -> std::io::Result<i32> {
    let action = if enabled { "enable" } else { "disable" };
    let [selector] = args else {
        eprintln!("usage: herdr machine {action} <label-or-id>");
        return Ok(2);
    };
    let mut catalog = load_catalog()?;
    let profile = match resolve_selector(&catalog, selector) {
        Ok(profile) => profile,
        Err(code) => return Ok(code),
    };
    let previous_selection = catalog.selected_profile.clone();
    if !catalog.set_enabled(&profile.id, enabled) {
        eprintln!("machine profile {} was not found", profile.id);
        return Ok(1);
    }
    store_catalog(&catalog)?;
    if catalog.selected_profile != previous_selection {
        catalog.store_selection().map_err(std::io::Error::other)?;
    }
    if !enabled && profile.enabled {
        crate::client::endpoint::notify_machine_teardown(&profile, "disable");
    }
    println!(
        "{} machine {}.",
        if enabled { "Enabled" } else { "Disabled" },
        profile.id
    );
    Ok(0)
}

fn load_catalog() -> std::io::Result<EndpointCatalog> {
    EndpointCatalog::load().map_err(std::io::Error::other)
}

fn store_catalog(catalog: &EndpointCatalog) -> std::io::Result<()> {
    catalog.store_profiles().map_err(std::io::Error::other)
}

// Kept for callers that validate a raw profile id.
#[allow(dead_code)]
fn parse_profile_id(raw: &str) -> Result<ProfileId, String> {
    ProfileId::parse(raw.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_aligns_columns_under_a_header() {
        let lines = format_table(
            &["ID", "LABEL", "SOCKET", "PLUGIN", "STATE"],
            &[
                vec![
                    "e901bdc9".into(),
                    "nixos".into(),
                    "/home/example/.local/share/herdr/machines/nixos/herdr.sock".into(),
                    "example.ssh".into(),
                    "enabled".into(),
                ],
                vec![
                    "a2851e72".into(),
                    "muse".into(),
                    "/home/example/.config/herdr-muse/herdr.sock".into(),
                    "-".into(),
                    "enabled".into(),
                ],
            ],
        );
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("ID"));
        assert!(lines[1].contains("example.ssh"));
        for line in &lines {
            assert_eq!(line.trim_end(), line, "no trailing whitespace: {line:?}");
        }
    }

    #[test]
    fn add_parser_accepts_only_the_socket_form() {
        for args in [
            vec!["--socket", "/tmp/herdr-muse/herdr.sock", "--label", "muse"],
            vec!["--label=muse", "--socket=/tmp/herdr-muse/herdr.sock"],
            vec!["--socket", "~/.config/herdr-muse/herdr.sock"],
            vec![
                "--socket",
                "/tmp/herdr.sock",
                "--plugin",
                "example.ssh",
                "--label",
                "nixos",
            ],
            vec!["--plugin=example.ssh", "--socket=/tmp/herdr.sock"],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let parsed = parse_add_args(&args).unwrap();
            assert!(!parsed.socket.is_empty(), "{args:?}");
        }
        let parsed = parse_add_args(&[
            "--socket".into(),
            "/tmp/herdr.sock".into(),
            "--plugin".into(),
            "example.ssh".into(),
        ])
        .unwrap();
        assert_eq!(parsed.plugin.as_deref(), Some("example.ssh"));
        assert_eq!(parsed.label, None);
    }

    #[test]
    fn add_parser_rejects_ssh_and_mixed_forms() {
        for args in [
            vec![],
            vec!["workstation.coder"],
            vec!["dev@workstation.coder"],
            vec!["ssh://dev@workstation.coder"],
            vec!["--socket", "/tmp/herdr.sock", "workstation.coder"],
            vec!["workstation.coder", "--socket", "/tmp/herdr.sock"],
            vec!["--socket", "/tmp/herdr.sock", "--remote-session", "agents"],
            vec!["--remote-session", "agents", "--socket", "/tmp/herdr.sock"],
            vec!["--socket", "/tmp/a.sock", "--socket", "/tmp/b.sock"],
            vec![
                "--socket",
                "/tmp/herdr.sock",
                "--plugin",
                "a",
                "--plugin",
                "b",
            ],
            vec!["--socket"],
            vec!["--socket", "/tmp/herdr.sock", "--label"],
            vec!["--label", "coder"],
            vec!["--plugin", "example.ssh"],
            vec!["--command", "ssh host herdr bridge"],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(parse_add_args(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn default_socket_label_uses_parent_directory() {
        assert_eq!(
            default_socket_label("/home/example/.config/herdr-muse/herdr.sock"),
            "muse"
        );
        assert_eq!(default_socket_label("/tmp/build/herdr.sock"), "build");
    }

    #[test]
    fn default_label_must_be_unique_and_fit() {
        let mut catalog = EndpointCatalog::default();
        catalog
            .add_socket("workbox", "/tmp/herdr-workbox/herdr.sock", None)
            .unwrap();
        assert!(check_default_label(&catalog, "other").is_ok());
        let duplicate = check_default_label(&catalog, "workbox").unwrap_err();
        assert!(duplicate.contains("--label"), "{duplicate}");
        let long = check_default_label(&catalog, &"h".repeat(MAX_LABEL_BYTES + 1)).unwrap_err();
        assert!(long.contains("--label"), "{long}");
    }

    #[test]
    fn list_rows_include_owner_and_no_credential_fields() {
        let encoded = serde_json::to_string(&MachineListRow {
            id: "0123456789abcdef0123456789abcdef",
            label: "nixos",
            kind: "socket",
            target: "/tmp/herdr-nixos/herdr.sock".into(),
            plugin: Some("example.ssh"),
            enabled: true,
            selected: false,
        })
        .unwrap();
        assert!(encoded.contains("\"plugin\":\"example.ssh\""));
        assert!(!encoded.contains("password"));
    }
}
