use std::io::IsTerminal as _;

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, SetAttribute};
use crossterm::{cursor, execute, terminal};
use serde::Serialize;

use crate::client::endpoint::{EndpointCatalog, ProfileId, MAX_LABEL_BYTES};

const HELP: &str = "Usage:
  herdr machine list [--json]
  herdr machine status [<label-or-id>] [--json]
  herdr machine reconnect <label-or-id>
  herdr machine add <ssh-target> [--label <label>] [--remote-session <name>]
  herdr machine add --socket <api-socket-path> [--label <label>]
  herdr machine add [--label <label>] --command <command> [args...]
  herdr machine rename <profile-id> --label <label>
  herdr machine remove <profile-id>
  herdr machine enable <profile-id>
  herdr machine disable <profile-id>

Adding an SSH machine prepares the remote Herdr installation and starts its
server before saving. Missing or incompatible installations require approval
in an interactive terminal.
Adding a socket machine only saves the path of a server API socket, for
example one forwarded from another machine; the socket does not need to exist
yet, and open clients reconnect when it appears. Herdr does not create or
manage the forward itself.
Adding a command machine saves a command argv (everything after --command,
executed directly without a shell) that bridges the Herdr client protocol
over its stdin/stdout, for example a socat or ssh bridge. The command is
spawned per connection and killed when the connection ends; it receives
HERDR_BRIDGE_KIND=client for the TUI stream and =api for --machine
commands, so one wrapper can serve both. Its stderr is captured for
diagnostics and never mixed into the protocol stream.
Changes apply automatically to open local Herdr clients.
Removing or disabling a machine leaves its remote sessions running.
Saved machines contain only a label, an SSH target with explicit Herdr
session, a socket path, or a command argv, and enabled state.
SSH credentials and key material remain owned by OpenSSH.";

#[derive(Serialize)]
struct MachineListRow<'a> {
    id: &'a str,
    label: &'a str,
    kind: &'static str,
    target: std::borrow::Cow<'a, str>,
    session: String,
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
    let profiles = catalog.profiles();
    let rows = profiles
        .iter()
        .map(|profile| MachineListRow {
            id: profile.profile_id().as_str(),
            label: profile.label(),
            kind: profile.kind(),
            target: std::borrow::Cow::Owned(profile.target_description()),
            session: if profile.kind() == "ssh" {
                profile.session_description()
            } else {
                String::new()
            },
            enabled: profile.enabled(),
            selected: catalog.selected_profile.as_ref() == Some(profile.profile_id()),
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
        &["ID", "LABEL", "KIND", "TARGET", "SESSION", "STATE"],
        &rows
            .iter()
            .map(|row| {
                vec![
                    row.id.to_owned(),
                    row.label.to_owned(),
                    row.kind.to_owned(),
                    row.target.clone().into_owned(),
                    if row.session.is_empty() {
                        "-".to_owned()
                    } else {
                        row.session.clone()
                    },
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
        Some(selector) => match super::target::resolve_machine(&catalog, selector) {
            Ok(profile) => vec![profile],
            Err(error) => {
                eprintln!("{error}");
                return Ok(2);
            }
        },
        None => catalog.profiles(),
    };
    let rows = profiles
        .into_iter()
        .map(|profile| {
            let (status, error) = if !profile.enabled() {
                ("disabled", None)
            } else {
                match profile.probe() {
                    Ok(()) => ("reachable", None),
                    Err(failure) => (
                        if failure.auth_required {
                            "auth required"
                        } else {
                            "error"
                        },
                        Some(failure.message),
                    ),
                }
            };
            MachineStatusRow {
                id: profile.profile_id().to_string(),
                label: profile.label().to_owned(),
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
            &["ID", "LABEL", "STATUS"],
            &rows
                .iter()
                .map(|row| vec![row.id.clone(), row.label.clone(), row.status.to_owned()])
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

fn reconnect(args: &[String]) -> std::io::Result<i32> {
    use std::io::IsTerminal;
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
    // Only SSH has interactive preparation to redo; every other provider
    // either answers its probe or open clients keep retrying.
    if !profile.requires_interactive_preparation() {
        return match profile.probe() {
            Ok(()) => {
                println!(
                    "Machine {} is reachable. Open Herdr clients retry within 30 seconds.",
                    profile.profile_id()
                );
                Ok(0)
            }
            Err(failure) => {
                eprintln!("{}. Open Herdr clients keep retrying.", failure.message);
                Ok(1)
            }
        };
    }
    let super::target::ResolvedMachine::Ssh(profile) = profile else {
        unreachable!("interactive preparation is SSH-only");
    };
    if !std::io::stdin().is_terminal() {
        eprintln!("reconnect requires an interactive terminal; use herdr machine status for noninteractive checks");
        return Ok(2);
    }
    let mut authentication = crate::remote::ssh_authentication_command(&profile.target)?;
    if !authentication.command.status()?.success() {
        eprintln!("SSH authentication failed; the saved machine was not changed.");
        return Ok(1);
    }
    crate::remote::check_saved_ssh(&profile.target, &profile.session)?;
    println!(
        "Machine {} is reachable. Open Herdr clients retry within 30 seconds.",
        profile.id
    );
    Ok(0)
}

#[derive(Debug, PartialEq, Eq)]
struct AddArgs {
    target: Option<String>,
    socket: Option<String>,
    command: Option<Vec<String>>,
    label: Option<String>,
    session: Option<String>,
}

fn parse_add_args(args: &[String]) -> Result<AddArgs, String> {
    let args = super::expand_equals_args(args, &["--label", "--remote-session", "--socket"]);
    let mut target = None;
    let mut socket = None;
    let mut command = None;
    let mut label = None;
    let mut session = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--command" {
            // Everything after --command is the command argv verbatim, so
            // it must be the last option; --label goes before it.
            if command.is_some() {
                return Err("--command can only be specified once".into());
            }
            let argv = args[index + 1..].to_vec();
            if argv.is_empty() {
                return Err("missing command after --command".into());
            }
            command = Some(argv);
            break;
        }
        let (name, value) = match args[index].as_str() {
            "--label" | "--remote-session" | "--socket" => {
                let Some(value) = args.get(index + 1) else {
                    return Err(format!("missing value for {}", args[index]));
                };
                index += 2;
                (args[index - 2].as_str(), value.clone())
            }
            positional if !positional.starts_with('-') && target.is_none() => {
                target = Some(positional.to_owned());
                index += 1;
                continue;
            }
            unknown => {
                return Err(format!("unknown machine add option: {unknown}"));
            }
        };
        match name {
            "--label" if label.is_none() => label = Some(value),
            "--socket" if socket.is_none() => socket = Some(value),
            "--socket" => {
                return Err("--socket can only be specified once".into());
            }
            "--remote-session" if session.is_none() => session = Some(value),
            "--remote-session" => {
                return Err("--remote-session can only be specified once".into());
            }
            "--label" => {
                return Err("--label can only be specified once".into());
            }
            _ => unreachable!("validated machine add option"),
        }
    }
    if [target.is_some(), socket.is_some(), command.is_some()]
        .iter()
        .filter(|present| **present)
        .count()
        > 1
    {
        return Err(
            "machine add takes one of an SSH target, --socket <path>, or --command <command...>"
                .into(),
        );
    }
    if socket.is_some() && session.is_some() {
        return Err("--remote-session does not apply to a socket machine".into());
    }
    if command.is_some() && session.is_some() {
        return Err("--remote-session does not apply to a command machine".into());
    }
    if target.is_none() && socket.is_none() && command.is_none() {
        return Err(
            "usage: herdr machine add <ssh-target> [--label <label>] [--remote-session <name>]
       herdr machine add --socket <api-socket-path> [--label <label>]
       herdr machine add [--label <label>] --command <command> [args...]"
                .to_owned(),
        );
    }
    Ok(AddArgs {
        target,
        socket,
        command,
        label,
        session,
    })
}

/// Names the machine after the SSH host, plus the session when it is not the default.
fn default_label(target: &str, session: &str) -> String {
    let url = target
        .strip_prefix("ssh://")
        .map(|authority| authority.trim_end_matches('/'));
    let authority = url.unwrap_or(target);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match (url, host.strip_prefix('[')) {
        (Some(_), Some(bracketed)) => bracketed.split_once(']').map_or(host, |(ip, _)| ip),
        (Some(_), None) => host.split_once(':').map_or(host, |(host, _)| host),
        (None, _) => host,
    };
    if session == crate::session::DEFAULT_SESSION_NAME {
        host.to_owned()
    } else {
        format!("{host}/{session}")
    }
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

fn add_socket(socket: &str, label: Option<String>) -> std::io::Result<i32> {
    let label_is_default = label.is_none();
    let label = label.unwrap_or_else(|| default_socket_label(socket));
    let mut catalog = load_catalog()?;
    if label_is_default {
        if let Err(error) = check_default_label(&catalog, &label) {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    let id = match catalog.add_socket(label, socket) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    };
    let stored_path = catalog
        .socket
        .iter()
        .find(|profile| profile.id == id)
        .map(|profile| profile.path.display().to_string())
        .unwrap_or_else(|| socket.to_owned());
    store_catalog(&catalog)?;
    println!("Saved socket machine {id} at {stored_path}.");
    println!("Open Herdr clients connect automatically when the socket is available.");
    Ok(0)
}

/// Names a command machine after the command's program basename.
fn default_command_label(command: &[String]) -> String {
    let program = command.first().map(String::as_str).unwrap_or("command");
    let base = program
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(program);
    base.to_owned()
}

fn add_command(command: Vec<String>, label: Option<String>) -> std::io::Result<i32> {
    let label_is_default = label.is_none();
    let label = label.unwrap_or_else(|| default_command_label(&command));
    let mut catalog = load_catalog()?;
    if label_is_default {
        if let Err(error) = check_default_label(&catalog, &label) {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    let id = match catalog.add_command(label, command.clone()) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    };
    store_catalog(&catalog)?;
    println!("Saved command machine {id}: {}", command.join(" "));
    println!("Open Herdr clients connect automatically.");
    Ok(0)
}

fn add(args: &[String]) -> std::io::Result<i32> {
    let AddArgs {
        target,
        socket,
        command,
        label,
        session,
    } = match parse_add_args(args) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("{error}");
            return Ok(2);
        }
    };
    if let Some(socket) = socket {
        return add_socket(&socket, label);
    }
    if let Some(command) = command {
        return add_command(command, label);
    }
    let Some(target) = target else {
        eprintln!(
            "usage: herdr machine add <ssh-target> [--label <label>] [--remote-session <name>]"
        );
        return Ok(2);
    };
    let mut setup = None;
    let session =
        if session.is_none() && std::io::stdin().is_terminal() && std::io::stderr().is_terminal() {
            let discovered = (|| {
                let connection = crate::remote::SavedSshSetup::connect(&target)?;
                let sessions = connection.running_sessions()?;
                let session = select_remote_session(&sessions, &target)?;
                setup = Some(connection);
                Ok::<_, std::io::Error>(session)
            })();
            match discovered {
                Ok(session) => session,
                Err(error) => {
                    eprintln!("error: {error}; machine was not saved");
                    crate::remote::print_saved_ssh_error_hint(&error, &target);
                    return Ok(1);
                }
            }
        } else {
            session.unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned())
        };
    let label_is_default = label.is_none();
    let label = label.unwrap_or_else(|| default_label(&target, &session));
    let mut catalog = load_catalog()?;
    if label_is_default {
        if let Err(error) = check_default_label(&catalog, &label) {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    match catalog.add_ssh(label.clone(), &target, session.clone()) {
        Ok(_) => {}
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    let metadata = match setup
        .map(Ok)
        .unwrap_or_else(|| crate::remote::SavedSshSetup::connect(&target))
        .and_then(|setup| setup.prepare(&session))
    {
        Ok(metadata) => metadata,
        Err(error) => {
            eprintln!("error: {error}; machine was not saved");
            crate::remote::print_saved_ssh_error_hint(&error, &target);
            return Ok(1);
        }
    };
    // Setup can wait for human approval. Do not overwrite catalog edits made meanwhile.
    let mut catalog = load_catalog().map_err(|error| {
        std::io::Error::other(format!(
            "remote prepared, but machine was not saved: {error}"
        ))
    })?;
    if label_is_default {
        if let Err(error) = check_default_label(&catalog, &label) {
            eprintln!("error: {error}; machine was not saved");
            return Ok(2);
        }
    }
    let id = match catalog.add_ssh(label, &target, &session) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    };
    store_catalog(&catalog).map_err(|error| {
        std::io::Error::other(format!(
            "remote prepared, but machine was not saved: {error}"
        ))
    })?;
    if let Some(metadata) = metadata {
        crate::client::endpoint::SshMetadataCache::new(id.as_str(), &target, &session)?
            .store(&metadata);
    }
    println!("Saved SSH machine {id}. Remote server is ready.");
    println!("Open Herdr clients connect automatically.");
    Ok(0)
}

fn select_remote_session(sessions: &[String], target: &str) -> std::io::Result<String> {
    match sessions {
        [] => return Ok(crate::session::DEFAULT_SESSION_NAME.to_owned()),
        [session] => return Ok(session.clone()),
        _ => {}
    }

    let _raw_mode = RawModeGuard::enable()?;
    let mut output = std::io::stderr();
    let mut selected = 0;
    render_remote_session_picker(&mut output, target, sessions, selected, false)?;
    loop {
        let Event::Key(key) = crossterm::event::read()? else {
            continue;
        };
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            continue;
        }
        match key.code {
            KeyCode::Up => selected = selected.checked_sub(1).unwrap_or(sessions.len() - 1),
            KeyCode::Down => selected = (selected + 1) % sessions.len(),
            KeyCode::Enter => return Ok(sessions[selected].clone()),
            KeyCode::Esc => break,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            _ => continue,
        }
        render_remote_session_picker(&mut output, target, sessions, selected, true)?;
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::Interrupted,
        "remote session selection cancelled",
    ))
}

struct RawModeGuard;

impl RawModeGuard {
    fn enable() -> std::io::Result<Self> {
        terminal::enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

fn render_remote_session_picker(
    output: &mut impl std::io::Write,
    target: &str,
    sessions: &[String],
    selected: usize,
    redraw: bool,
) -> std::io::Result<()> {
    if redraw {
        execute!(output, cursor::MoveUp((sessions.len() + 2) as u16))?;
    }
    execute!(output, terminal::Clear(terminal::ClearType::CurrentLine))?;
    write!(output, "Running sessions on {target}:\r\n")?;
    for (index, session) in sessions.iter().enumerate() {
        execute!(output, terminal::Clear(terminal::ClearType::CurrentLine))?;
        if index == selected {
            execute!(output, SetAttribute(Attribute::Bold))?;
            write!(output, "> {session}")?;
            execute!(output, SetAttribute(Attribute::Reset))?;
            write!(output, "\r\n")?;
        } else {
            write!(output, "  {session}\r\n")?;
        }
    }
    execute!(output, terminal::Clear(terminal::ClearType::CurrentLine))?;
    write!(output, "↑/↓ select · Enter confirm · Esc cancel\r\n")?;
    output.flush()
}

fn rename(args: &[String]) -> std::io::Result<i32> {
    let args = super::expand_equals_args(args, &["--label"]);
    let [raw_id, flag, label] = args.as_slice() else {
        eprintln!("usage: herdr machine rename <profile-id> --label <label>");
        return Ok(2);
    };
    if flag != "--label" {
        eprintln!("usage: herdr machine rename <profile-id> --label <label>");
        return Ok(2);
    }
    let id = match ProfileId::parse(raw_id.clone()) {
        Ok(id) => id,
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    };
    let mut catalog = load_catalog()?;
    match catalog.rename_profile(&id, label) {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("machine profile {id} was not found");
            return Ok(1);
        }
        Err(error) => {
            eprintln!("error: {error}");
            return Ok(2);
        }
    }
    store_catalog(&catalog)?;
    println!("Renamed machine {id}.");
    Ok(0)
}

fn remove(args: &[String]) -> std::io::Result<i32> {
    let Some(id) = one_profile_id(args, "usage: herdr machine remove <profile-id>")? else {
        return Ok(2);
    };
    let mut catalog = load_catalog()?;
    let previous_selection = catalog.selected_profile.clone();
    let metadata_cache = catalog
        .ssh
        .iter()
        .find(|profile| profile.id == id)
        .map(|profile| {
            crate::client::endpoint::SshMetadataCache::new(
                id.as_str(),
                &profile.target,
                &profile.session,
            )
        })
        .transpose()?;
    if !catalog.remove_profile(&id) {
        eprintln!("machine profile {id} was not found");
        return Ok(1);
    }
    store_catalog(&catalog)?;
    if let Some(cache) = metadata_cache {
        cache.invalidate();
    }
    if catalog.selected_profile != previous_selection {
        catalog.store_selection().map_err(std::io::Error::other)?;
    }
    println!("Removed machine {id}.");
    Ok(0)
}

fn set_enabled(args: &[String], enabled: bool) -> std::io::Result<i32> {
    let action = if enabled { "enable" } else { "disable" };
    let usage = format!("usage: herdr machine {action} <profile-id>");
    let Some(id) = one_profile_id(args, &usage)? else {
        return Ok(2);
    };
    let mut catalog = load_catalog()?;
    let previous_selection = catalog.selected_profile.clone();
    if !catalog.set_enabled(&id, enabled) {
        eprintln!("machine profile {id} was not found");
        return Ok(1);
    }
    store_catalog(&catalog)?;
    if catalog.selected_profile != previous_selection {
        catalog.store_selection().map_err(std::io::Error::other)?;
    }
    println!(
        "{} machine {id}.",
        if enabled { "Enabled" } else { "Disabled" }
    );
    Ok(0)
}

fn one_profile_id(args: &[String], usage: &str) -> std::io::Result<Option<ProfileId>> {
    let [raw] = args else {
        eprintln!("{usage}");
        return Ok(None);
    };
    match ProfileId::parse(raw.clone()) {
        Ok(id) => Ok(Some(id)),
        Err(error) => {
            eprintln!("error: {error}");
            Ok(None)
        }
    }
}

fn load_catalog() -> std::io::Result<EndpointCatalog> {
    EndpointCatalog::load().map_err(std::io::Error::other)
}

fn store_catalog(catalog: &EndpointCatalog) -> std::io::Result<()> {
    catalog.store_profiles().map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_aligns_columns_under_a_header() {
        let lines = format_table(
            &["ID", "LABEL", "KIND", "TARGET", "SESSION", "STATE"],
            &[
                vec![
                    "e901bdc9".into(),
                    "phone-ts".into(),
                    "ssh".into(),
                    "phone-ts".into(),
                    "default".into(),
                    "enabled".into(),
                ],
                vec![
                    "a2851e72".into(),
                    "muse".into(),
                    "socket".into(),
                    "/home/michi/.config/herdr-muse/herdr.sock".into(),
                    "-".into(),
                    "enabled".into(),
                ],
            ],
        );
        assert_eq!(
            lines,
            vec![
                "ID        LABEL     KIND    TARGET                                     SESSION  STATE",
                "e901bdc9  phone-ts  ssh     phone-ts                                   default  enabled",
                "a2851e72  muse      socket  /home/michi/.config/herdr-muse/herdr.sock  -        enabled",
            ]
        );
        for line in &lines {
            assert_eq!(line.trim_end(), line, "no trailing whitespace: {line:?}");
        }
    }

    #[test]
    fn add_parser_preserves_values_across_argument_orders() {
        for (args, session) in [
            (vec!["--label", "coder", "workstation.coder"], None),
            (vec!["workstation.coder", "--label", "coder"], None),
            (
                vec![
                    "--remote-session",
                    "agents",
                    "workstation.coder",
                    "--label",
                    "coder",
                ],
                Some("agents"),
            ),
            (
                vec![
                    "--label=coder",
                    "--remote-session=agents",
                    "workstation.coder",
                ],
                Some("agents"),
            ),
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(
                parse_add_args(&args).unwrap(),
                AddArgs {
                    target: Some("workstation.coder".into()),
                    socket: None,
                    command: None,
                    label: Some("coder".into()),
                    session: session.map(str::to_owned),
                },
                "{args:?}"
            );
        }
    }

    #[test]
    fn add_parser_captures_command_argv_verbatim() {
        let parsed = parse_add_args(&[
            "--label".to_owned(),
            "bridge".to_owned(),
            "--command".to_owned(),
            "socat".to_owned(),
            "-".to_owned(),
            "UNIX-CONNECT:/tmp/x.sock".to_owned(),
        ])
        .unwrap();
        assert_eq!(parsed.label.as_deref(), Some("bridge"));
        assert_eq!(
            parsed.command,
            Some(vec![
                "socat".to_owned(),
                "-".to_owned(),
                "UNIX-CONNECT:/tmp/x.sock".to_owned()
            ])
        );
        assert_eq!(parsed.target, None);
        assert_eq!(parsed.socket, None);
        // Mixed forms and empty commands are rejected.
        for args in [
            vec!["host", "--command", "true"],
            vec!["--socket", "/tmp/x.sock", "--command", "true"],
            vec!["--command"],
            vec!["--remote-session", "agents", "--command", "true"],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(parse_add_args(&args).is_err(), "{args:?}");
        }
        assert_eq!(
            default_command_label(&["/usr/bin/socat".to_owned()]),
            "socat"
        );
    }

    #[test]
    fn add_parser_leaves_label_unset_without_flag() {
        let parsed = parse_add_args(&["workstation.coder".to_owned()]).unwrap();
        assert_eq!(parsed.socket, None);
        assert_eq!(parsed.label, None);
        assert_eq!(parsed.session, None);
    }

    #[test]
    fn default_label_uses_ssh_host_and_non_default_session() {
        for (target, session, label) in [
            ("workbox", "default", "workbox"),
            ("dev@workbox", "default", "workbox"),
            ("workbox", "agents", "workbox/agents"),
            ("ssh://workbox", "default", "workbox"),
            ("ssh://dev@workbox:2222", "default", "workbox"),
            ("ssh://dev@[::1]:2222", "agents", "::1/agents"),
            ("ssh://dev@workbox/", "default", "workbox"),
            ("ssh://dev@workbox:2222/", "agents", "workbox/agents"),
        ] {
            assert_eq!(default_label(target, session), label, "{target} {session}");
        }
    }

    #[test]
    fn default_label_must_be_unique_and_fit() {
        let mut catalog = EndpointCatalog::default();
        catalog.add_ssh("workbox", "workbox", "default").unwrap();

        assert!(check_default_label(&catalog, "workbox/agents").is_ok());
        let duplicate = check_default_label(&catalog, "workbox").unwrap_err();
        assert!(duplicate.contains("--label"), "{duplicate}");
        let long = check_default_label(&catalog, &"h".repeat(MAX_LABEL_BYTES + 1)).unwrap_err();
        assert!(long.contains("--label"), "{long}");
    }

    #[test]
    fn add_parser_rejects_incomplete_duplicate_and_extra_arguments() {
        for args in [
            vec![],
            vec!["--label", "coder"],
            vec!["workstation.coder", "--label"],
            vec!["workstation.coder", "--label", "coder", "--remote-session"],
            vec!["--label", "coder", "--label", "other", "workstation.coder"],
            vec![
                "workstation.coder",
                "--label",
                "coder",
                "--remote-session",
                "a",
                "--remote-session",
                "b",
            ],
            vec!["--label", "coder", "workstation.coder", "other-host"],
            vec!["--unknown", "workstation.coder", "--label", "coder"],
            vec!["--label", "--remote-session", "agents", "workstation.coder"],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(parse_add_args(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn add_parser_accepts_socket_machines_and_rejects_mixed_forms() {
        for args in [
            vec!["--socket", "/tmp/herdr-muse/herdr.sock", "--label", "muse"],
            vec!["--label=muse", "--socket=/tmp/herdr-muse/herdr.sock"],
            vec!["--socket", "~/.config/herdr-muse/herdr.sock"],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let parsed = parse_add_args(&args).unwrap();
            assert!(parsed.socket.is_some(), "{args:?}");
            assert_eq!(parsed.target, None);
            assert_eq!(parsed.session, None);
        }
        for args in [
            vec!["--socket", "/tmp/herdr.sock", "workstation.coder"],
            vec!["--socket", "/tmp/herdr.sock", "--remote-session", "agents"],
            vec!["--socket", "/tmp/a.sock", "--socket", "/tmp/b.sock"],
            vec!["--socket"],
            vec!["--socket", "/tmp/herdr.sock", "--label"],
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
    fn profile_id_parser_rejects_target_text() {
        assert!(one_profile_id(&["build.example".into()], "usage")
            .unwrap()
            .is_none());
    }

    #[test]
    fn list_rows_do_not_have_credential_fields() {
        let encoded = serde_json::to_string(&MachineListRow {
            id: "0123456789abcdef0123456789abcdef",
            label: "Build",
            kind: "ssh",
            target: std::borrow::Cow::Borrowed("dev@build"),
            session: "agents".to_owned(),
            enabled: true,
            selected: false,
        })
        .unwrap();
        assert!(!encoded.contains("password"));
        assert!(!encoded.contains("key"));
    }
}
