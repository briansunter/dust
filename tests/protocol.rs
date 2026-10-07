use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

fn workdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dust-proto-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_dust"))
}

struct Proc {
    child: Child,
    stdin: ChildStdin,
    lines: std::io::Lines<BufReader<ChildStdout>>,
}

fn spawn(args: &[&str], dir: &PathBuf) -> Proc {
    let mut child = Command::new(bin())
        .arg("--workspace")
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    Proc {
        child,
        stdin,
        lines: BufReader::new(stdout).lines(),
    }
}

impl Proc {
    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{}", v).unwrap();
    }
    fn send_raw(&mut self, s: &str) {
        self.stdin.write_all(s.as_bytes()).unwrap();
        self.stdin.write_all(b"\n").unwrap();
    }
    fn recv(&mut self) -> Value {
        let line = self.lines.next().unwrap().unwrap();
        // Every stdout line must be pure protocol JSON.
        serde_json::from_str(&line).unwrap()
    }
    fn finish(mut self) -> Vec<Value> {
        drop(self.stdin);
        let mut out = vec![];
        for line in self.lines.by_ref() {
            out.push(serde_json::from_str::<Value>(&line.unwrap()).unwrap());
        }
        let status = self.child.wait().unwrap();
        assert!(status.success());
        out
    }
}

fn edit_batch(rev: u64) -> Value {
    json!({
        "tool": "edit",
        "arguments": {
            "expected_revision": rev,
            "commands": [
                {"op": "add_layer", "name": "fx"},
                {"op": "stamp", "frame": 0, "layer": 1, "x": 0, "y": 0,
                 "rows": ["##", "##"], "colors": {"#": [1, 2, 3, 255]}},
                {"op": "add_frame", "copy": 0, "duration_ms": 200},
                {"op": "set_tags", "tags": [{"name": "idle", "from": 0, "to": 1}]}
            ]
        }
    })
}

#[test]
fn jsonl_workflow_creates_inspects_and_exports() {
    let dir = workdir("run");
    let mut p = spawn(&["run"], &dir);
    p.send(
        &json!({"tool": "document_new", "arguments": {"name": "agent", "width": 16, "height": 16}}),
    );
    let r = p.recv();
    assert!(r["ok"].as_bool().unwrap());
    assert_eq!(r["result"]["revision"].as_u64().unwrap(), 1);

    p.send(&edit_batch(1));
    let r = p.recv();
    assert!(r["ok"].as_bool().unwrap(), "{r}");
    assert_eq!(r["result"]["revision"].as_u64().unwrap(), 2);

    // Exact regional pixels.
    p.send(
        &json!({"tool": "pixels", "arguments": {"frame": 0, "layer": 1,
        "rect": {"x": 0, "y": 0, "width": 2, "height": 2}}}),
    );
    let r = p.recv();
    assert!(r["ok"].as_bool().unwrap());
    assert_eq!(r["result"]["rows"][0][0], json!([1, 2, 3, 255]));

    // Scaled PNG preview decodes to the requested size.
    p.send(&json!({"tool": "preview", "arguments": {"frame": 0, "scale": 2}}));
    let r = p.recv();
    assert!(r["ok"].as_bool().unwrap());
    let raw = base64_body(r["result"]["data"].as_str().unwrap());
    let img = image::load_from_memory(&raw).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (32, 32));

    p.send(&json!({"tool": "document_save", "arguments": {"path": "a.dust"}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "export", "arguments": {"path": "a.png", "format": "png"}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "export", "arguments": {"path": "a-sheet.png", "format": "sheet", "columns": 2}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "export", "arguments": {"path": "a.gif", "format": "gif"}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "export", "arguments": {"path": "a.gpl", "format": "palette"}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "undo", "arguments": {}}));
    assert!(p.recv()["ok"].as_bool().unwrap());
    let rest = p.finish();
    assert!(rest.is_empty());
    assert!(dir.join("a.dust").exists());
    assert!(dir.join("a-sheet.json").exists());
    assert!(dir.join("a.gif").exists());
}

fn base64_body(s: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s).unwrap()
}

#[test]
fn jsonl_adversarial_failures_preserve_state() {
    let dir = workdir("adversarial");
    let mut p = spawn(&["run"], &dir);
    p.send(&json!({"tool": "document_new", "arguments": {"name": "x", "width": 8, "height": 8}}));
    assert!(p.recv()["ok"].as_bool().unwrap()); // revision 1
    p.send(&edit_batch(1));
    assert!(p.recv()["ok"].as_bool().unwrap()); // revision 2

    // Stale revision fails and changes nothing.
    p.send(&edit_batch(1));
    let r = p.recv();
    assert!(!r["ok"].as_bool().unwrap(), "{r}");
    assert!(r["error"].as_str().unwrap().contains("revision"));
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    assert_eq!(p.recv()["result"]["revision"].as_u64().unwrap(), 2);

    // Invalid command fails atomically: no partial layer creation.
    p.send(
        &json!({"tool": "edit", "arguments": {"expected_revision": 2, "commands": [
            {"op": "add_layer", "name": "ghost"},
            {"op": "stroke", "frame": 0, "layer": 77, "points": [[0, 0]], "color": [1, 1, 1, 255]}
        ]}}),
    );
    let r = p.recv();
    assert!(!r["ok"].as_bool().unwrap(), "{r}");
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    let info = p.recv();
    assert_eq!(info["result"]["revision"].as_u64().unwrap(), 2);
    let layers = info["result"]["layers"].as_array().unwrap();
    assert!(!layers.iter().any(|l| l["name"] == json!("ghost")));

    // Workspace escape, oversized read, unknown tool, malformed JSON.
    p.send(&json!({"tool": "document_save", "arguments": {"path": "../evil.dust"}}));
    assert!(!p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "pixels", "arguments": {"frame": 0,
        "rect": {"x": 0, "y": 0, "width": 4096, "height": 4096}}}));
    assert!(!p.recv()["ok"].as_bool().unwrap());
    p.send(&json!({"tool": "nope", "arguments": {}}));
    assert!(!p.recv()["ok"].as_bool().unwrap());
    p.send_raw("{not json");
    let r = p.recv();
    assert!(!r["ok"].as_bool().unwrap());
    p.finish();
}

#[test]
fn mcp_serves_real_clients_with_errors_and_images() {
    let dir = workdir("mcp");
    let mut p = spawn(&["mcp"], &dir);
    p.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"}));
    let r = p.recv();
    assert_eq!(
        r["result"]["protocolVersion"].as_str().unwrap(),
        "2025-11-25"
    );
    assert_eq!(r["result"]["serverInfo"]["name"].as_str().unwrap(), "dust");

    // Notifications (no id) get no reply: only the ping answers.
    p.send(&json!({"jsonrpc": "2.0", "method": "ping"}));
    p.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
    let r = p.recv();
    assert_eq!(r["id"].as_u64().unwrap(), 2);

    p.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}));
    let r = p.recv();
    let names: Vec<_> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    for need in [
        "document_new",
        "edit",
        "pixels",
        "preview",
        "export",
        "undo",
        "command_schema",
    ] {
        assert!(names.contains(&need.to_string()), "{names:?}");
    }

    p.send(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {"name": "document_new", "arguments": {"name": "m", "width": 8, "height": 8}}}));
    assert!(!p.recv()["result"]["isError"].as_bool().unwrap());
    p.send(&json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
    "params": {"name": "edit", "arguments": {"expected_revision": 1, "commands": [
        {"op": "stamp", "frame": 0, "layer": 0, "x": 0, "y": 0,
         "rows": ["#"], "colors": {"#": [9, 9, 9, 255]}}
    ]}}}));
    let r = p.recv();
    assert!(!r["result"]["isError"].as_bool().unwrap(), "{r}");

    // Image content for preview.
    p.send(&json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call",
        "params": {"name": "preview", "arguments": {"frame": 0, "scale": 1}}}));
    let r = p.recv();
    let content = &r["result"]["content"][0];
    assert_eq!(content["type"].as_str().unwrap(), "image");
    assert_eq!(content["mimeType"].as_str().unwrap(), "image/png");

    // Tool errors come back as isError, unknown methods as JSON-RPC errors.
    p.send(&json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {"name": "bogus", "arguments": {}}}));
    assert!(p.recv()["result"]["isError"].as_bool().unwrap());
    p.send(&json!({"jsonrpc": "2.0", "id": 8, "method": "nope/method"}));
    let r = p.recv();
    assert!(r.get("error").is_some());
    p.send_raw("{broken");
    let r = p.recv();
    assert!(r.get("error").is_some());
    p.finish();
}

#[test]
fn edit_requires_expected_revision() {
    let dir = workdir("rev-required");
    let mut p = spawn(&["run"], &dir);
    p.send(&json!({"tool": "document_new", "arguments": {"name": "r", "width": 8, "height": 8}}));
    assert!(p.recv()["ok"].as_bool().unwrap()); // revision 1
    // Omitted revision is rejected and preserves state.
    p.send(&json!({"tool": "edit", "arguments": {"commands": [
        {"op": "add_layer", "name": "ghost"}
    ]}}));
    let r = p.recv();
    assert!(!r["ok"].as_bool().unwrap(), "{r}");
    assert!(r["error"].as_str().unwrap().contains("expected_revision"));
    // Explicit null is rejected the same way.
    p.send(
        &json!({"tool": "edit", "arguments": {"expected_revision": null, "commands": [
            {"op": "add_layer", "name": "ghost"}
        ]}}),
    );
    let r = p.recv();
    assert!(!r["ok"].as_bool().unwrap(), "{r}");
    p.send(&json!({"tool": "document_info", "arguments": {}}));
    let info = p.recv();
    assert_eq!(info["result"]["revision"].as_u64().unwrap(), 1);
    assert_eq!(info["result"]["layers"].as_array().unwrap().len(), 1);
    p.finish();
}

#[test]
fn run_sheet_case_variant_alias_rejected_before_mutation() {
    // Actual `run` protocol process on a fresh isolated workspace: seeded
    // sentinel at upper/mixed-case alias must survive, export fails, and no
    // metadata/lock/journal/temp appears. Uses the shared library guard via
    // protocol (no duplicate weak check).
    for name in ["alias.JSON", "aliasmixed.JsOn"] {
        let dir = workdir(&format!("run-alias-{}", name.replace('.', "-")));
        let sentinel = b"SENTINEL-PROTO-v1";
        std::fs::write(dir.join(name), sentinel).unwrap();
        let mut p = spawn(&["run"], &dir);
        p.send(
            &json!({"tool": "document_new", "arguments": {"name": "a", "width": 8, "height": 8}}),
        );
        assert!(p.recv()["ok"].as_bool().unwrap());
        p.send(&json!({"tool": "export", "arguments": {"path": name, "format": "sheet"}}));
        let r = p.recv();
        assert!(!r["ok"].as_bool().unwrap(), "{name}: {r}");
        assert!(
            r["error"].as_str().unwrap().contains("alias"),
            "{name}: {r}"
        );
        p.finish();
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), sentinel, "{name}");
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files, vec![name.to_string()], "{name}: {files:?}");
    }
}
