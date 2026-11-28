//! The binary speaks MCP over standard input and output.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

#[test]
fn the_binary_answers_over_stdio_with_a_simulated_printer() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_terramold-mcp"))
        .args(["--speed", "100"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |stdin: &mut std::process::ChildStdin, message: Value| -> Value {
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };

    let init = ask(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "test", "version": "0"}}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "terramold");
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("sha256:"),
        "the demo input is announced"
    );

    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();
    let machines = ask(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "list_machines", "arguments": {}}}),
    );
    assert_eq!(
        machines["result"]["structuredContent"]["machines"][0]["name"],
        "sim-printer-1"
    );

    drop(stdin);
    assert!(child.wait().unwrap().success(), "exits when input closes");
}

#[test]
fn the_binary_rejects_unknown_options() {
    let status = Command::new(env!("CARGO_BIN_EXE_terramold-mcp"))
        .arg("--nonsense")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
}
