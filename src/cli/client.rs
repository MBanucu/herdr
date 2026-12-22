use clap::{ArgMatches, Command};

use crate::api::schema::{EmptyParams, Method, Request};

use super::projection::{self, ParseError};

pub(crate) fn command() -> Command {
    Command::new("client")
        .about("Inspect the attached client shell")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(Command::new("overlay").about("Show the client overlay currently open, if any"))
}

fn request(matches: &ArgMatches) -> Result<Request, ParseError> {
    match matches.subcommand() {
        Some(("overlay", _)) => Ok(Request {
            id: "cli:client:overlay".into(),
            method: Method::ClientOverlayGet(EmptyParams::default()),
        }),
        _ => Err(ParseError::Usage("expected client overlay".into())),
    }
}

pub(super) fn run(args: &[String]) -> std::io::Result<i32> {
    match projection::parse(command(), args, request) {
        Ok(request) => super::print_response(&super::send_request(&request)?),
        Err(ParseError::Clap(error)) => super::print_clap_error(&error),
        Err(ParseError::Usage(message)) => {
            eprintln!("{message}");
            Ok(2)
        }
        Err(ParseError::Io(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_overlay_binding_preserves_literal_request() {
        let args = vec!["overlay".to_string()];
        let actual = projection::parse(command(), &args, request).expect("valid client command");
        assert_eq!(
            serde_json::to_value(actual).expect("request JSON"),
            serde_json::json!({
                "id": "cli:client:overlay",
                "method": "client.overlay.get",
                "params": {},
            })
        );
    }

    #[test]
    fn client_binding_help_and_invalid_arity_stop_before_transport() {
        command().debug_assert();
        for args in [vec![], vec!["overlay", "extra"], vec!["bogus"]] {
            let args: Vec<_> = args.into_iter().map(String::from).collect();
            assert!(
                matches!(projection::parse(command(), &args, request), Err(ParseError::Clap(error)) if error.exit_code() == 2)
            );
        }
        let args = vec!["overlay".into(), "--help".into()];
        assert!(
            matches!(projection::parse(command(), &args, request), Err(ParseError::Clap(error)) if error.exit_code() == 0)
        );
    }
}
