#![cfg(unix)]

//! Socket-only saved machines end to end: a second real server is registered
//! by its API socket path, listed with its owning plugin, routed to with
//! `--machine`, disabled, enabled, and removed. The SSH add form and
//! `--remote` are rejected.

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

struct Harness {
    root: PathBuf,
    server: Option<Child>,
}

impl Harness {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = PathBuf::from(format!(
            "/tmp/hms-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        for dir in [
            "home",
            "config",
            "state",
            "runtime",
            "machine-config",
            "machine-runtime",
            "machines/box",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        Self { root, server: None }
    }

    fn machine_socket(&self) -> PathBuf {
        self.root.join("machines/box/herdr.sock")
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_herdr"));
        command
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_RUNTIME_DIR", self.root.join("runtime"))
            .env("HERDR_SOCKET_PATH", self.root.join("runtime/herdr.sock"))
            .env("SHELL", "/bin/sh")
            .env("PATH", "/usr/bin:/bin");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }

    fn start_machine_server(&mut self) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_herdr"));
        command
            .arg("server")
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("machine-config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_RUNTIME_DIR", self.root.join("machine-runtime"))
            .env("HERDR_SOCKET_PATH", self.machine_socket())
            .env("SHELL", "/bin/sh")
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.server = Some(command.spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(15);
        while !self.machine_socket().exists() {
            assert!(
                Instant::now() < deadline,
                "machine server socket never appeared"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(mut server) = self.server.take() {
            let _ = server.kill();
            let _ = server.wait();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn socket_machine_lifecycle_and_routing() {
    let mut harness = Harness::new();
    harness.start_machine_server();
    let socket = harness.machine_socket();
    let socket = socket.to_str().unwrap();

    // The SSH add form and --remote are gone.
    let output = harness.run(&["machine", "add", "user@box", "--label", "box"]);
    assert!(!output.status.success(), "{}", stdout(&output));
    let output = harness.run(&["--remote", "box"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("socket-only"),
        "{}",
        stderr(&output)
    );

    let output = harness.run(&[
        "machine",
        "add",
        "--socket",
        socket,
        "--label",
        "box",
        "--plugin",
        "example.ssh",
    ]);
    assert!(output.status.success(), "{}", stderr(&output));

    // Label collisions are rejected.
    let output = harness.run(&["machine", "add", "--socket", socket, "--label", "box"]);
    assert!(!output.status.success());

    let output = harness.run(&["machine", "list", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let rows: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(rows[0]["label"], "box");
    assert_eq!(rows[0]["kind"], "socket");
    assert_eq!(rows[0]["plugin"], "example.ssh");
    assert_eq!(rows[0]["target"], socket);
    assert_eq!(rows[0]["enabled"], true);

    let output = harness.run(&["machine", "status", "box", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let rows: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(rows[0]["status"], "reachable");
    assert_eq!(rows[0]["plugin"], "example.ssh");

    // --machine routes API commands to the socket machine.
    let output = harness.run(&["--machine", "box", "workspace", "list"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("workspaces"),
        "{}",
        stdout(&output)
    );

    // Disable and remove succeed even though the owning plugin is not
    // installed; the teardown notification degrades to a warning.
    let output = harness.run(&["machine", "disable", "box"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("example.ssh"),
        "{}",
        stderr(&output)
    );

    let output = harness.run(&["machine", "status", "box", "--json"]);
    let rows: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(rows[0]["status"], "disabled");

    let output = harness.run(&["machine", "enable", "box"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let output = harness.run(&["machine", "remove", "box"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let output = harness.run(&["machine", "list", "--json"]);
    let rows: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 0);
}
