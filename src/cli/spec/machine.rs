use clap::{Arg, Command};

use super::{json_flag, option};

pub(super) fn command() -> Command {
    Command::new("machine")
        .about("Manage saved SSH, socket, and command machines")
        .subcommand(
            Command::new("list")
                .about("List saved machines")
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("status")
                .about("Check saved machines without prompting for authentication")
                .arg(Arg::new("machine").value_name("LABEL_OR_ID"))
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("reconnect")
                .about("Authenticate a saved machine in this terminal and verify connectivity")
                .arg(Arg::new("machine").value_name("LABEL_OR_ID").required(true)),
        )
        .subcommand(
            Command::new("add")
                .about("Prepare the remote Herdr server and save an SSH machine, or save a socket or command machine")
                .arg(
                    Arg::new("ssh-target").value_name("SSH_TARGET"),
                )
                .arg(
                    option("label", "LABEL").help(
                        "Set the machine label shown in the sidebar (defaults to the SSH host, or host/session)",
                    ),
                )
                .arg(option("socket", "API_SOCKET_PATH").help(
                    "Save a socket machine for this server API socket path instead of an SSH target",
                ))
                .arg(
                    Arg::new("command")
                        .long("command")
                        .value_name("COMMAND")
                        .num_args(1..)
                        .allow_hyphen_values(true)
                        .help("Save a command machine: everything after --command is the argv bridging the client protocol over stdin/stdout"),
                )
                .arg(
                    option("remote-session", "NAME")
                        .help("Select a session explicitly (default without an interactive terminal)"),
                ),
        )
        .subcommand(
            profile_command("rename", "Rename a saved machine").arg(
                option("label", "LABEL")
                    .required(true)
                    .help("Set the machine label shown in the sidebar"),
            ),
        )
        .subcommand(profile_command("remove", "Remove a saved machine"))
        .subcommand(profile_command("enable", "Enable a saved machine"))
        .subcommand(profile_command("disable", "Disable a saved machine"))
}

fn profile_command(name: &'static str, about: &'static str) -> Command {
    Command::new(name).about(about).arg(
        Arg::new("profile-id")
            .value_name("PROFILE_ID")
            .required(true),
    )
}
