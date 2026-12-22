use clap::{Arg, Command};

use super::{json_flag, option};

pub(super) fn command() -> Command {
    Command::new("machine")
        .about("Manage saved socket machines")
        .subcommand(
            Command::new("list")
                .about("List saved machines")
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("status")
                .about("Check saved machines and their owning plugins' health answers")
                .arg(Arg::new("machine").value_name("LABEL_OR_ID"))
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("reconnect")
                .about("Verify a saved machine's socket is reachable")
                .arg(Arg::new("machine").value_name("LABEL_OR_ID").required(true)),
        )
        .subcommand(
            Command::new("add")
                .about("Save a socket machine for a server API socket path")
                .arg(
                    option("socket", "API_SOCKET_PATH")
                        .required(true)
                        .help("Path of the server API socket; the client socket is derived from it"),
                )
                .arg(option("label", "LABEL").help(
                    "Set the machine label shown in the sidebar (defaults to the socket's parent directory)",
                ))
                .arg(option("plugin", "PLUGIN_ID").help(
                    "Attribute the machine to the plugin that owns its transport",
                )),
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
    Command::new(name)
        .about(about)
        .arg(Arg::new("machine").value_name("LABEL_OR_ID").required(true))
}
