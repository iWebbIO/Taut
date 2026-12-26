#![forbid(unsafe_code)]
#![deny(warnings)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("taut_cli_dump_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_dump_exports_markdown_mermaid_dot_json_and_file_output() {
    let dir = temp_dir("formats");
    let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/multi-skill/incident_triage.taut.toml");
    let bundle_path = dir.join("incident.taut");

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            manifest_path.to_str().expect("manifest path"),
            "-o",
            bundle_path.to_str().expect("bundle path"),
        ])
        .output()
        .expect("run taut compile");
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    // Default Markdown audit report
    let md = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["dump", bundle_path.to_str().expect("bundle path")])
        .output()
        .expect("run taut dump");
    assert!(
        md.status.success(),
        "dump markdown failed: {}",
        String::from_utf8_lossy(&md.stderr)
    );
    let md_stdout = String::from_utf8(md.stdout).expect("utf8");
    assert!(md_stdout.contains("## State Graph (Mermaid)"));
    assert!(md_stdout.contains("## Shard Inventory"));
    assert!(md_stdout.contains("## Tool Matrix"));
    assert!(md_stdout.contains("## Node Binding Summary"));

    // Mermaid format
    let mmd = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "dump",
            bundle_path.to_str().expect("bundle path"),
            "--format",
            "mermaid",
        ])
        .output()
        .expect("run taut dump --format mermaid");
    assert!(mmd.status.success());
    let mmd_stdout = String::from_utf8(mmd.stdout).expect("utf8");
    assert!(mmd_stdout.starts_with("flowchart TD"));
    assert!(mmd_stdout.contains("START((Start)) --> N"));

    // Graphviz DOT format written to file via --out
    let dot_file = dir.join("graph.dot");
    let dot = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "dump",
            bundle_path.to_str().expect("bundle path"),
            "--format",
            "dot",
            "--out",
            dot_file.to_str().expect("dot path"),
        ])
        .output()
        .expect("run taut dump --format dot --out");
    assert!(dot.status.success());
    let dot_stdout = String::from_utf8(dot.stdout).expect("utf8");
    assert!(dot_stdout.contains("wrote dot dump"));
    let dot_contents = fs::read_to_string(&dot_file).expect("read dot file");
    assert!(dot_contents.starts_with("digraph taut_bundle {"));
    assert!(dot_contents.contains("START -> N"));

    // JSON format
    let json = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "dump",
            bundle_path.to_str().expect("bundle path"),
            "--format",
            "json",
        ])
        .output()
        .expect("run taut dump --format json");
    assert!(json.status.success());
    let json_stdout = String::from_utf8(json.stdout).expect("utf8");
    assert!(json_stdout.contains(r#""idle_context_tokens":0"#));
    assert!(json_stdout.contains(r#""shards":["#));
    assert!(json_stdout.contains(r#""tools":["#));
    assert!(json_stdout.contains(r#""nodes":["#));

    // Corrupted bundle must fail cleanly
    let bad_bundle = dir.join("corrupt.taut");
    fs::write(&bad_bundle, b"NOT_A_VALID_TAUT_BUNDLE").expect("write bad bundle");
    let failed = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["dump", bad_bundle.to_str().expect("bad path")])
        .output()
        .expect("run taut dump on corrupt bundle");
    assert!(!failed.status.success());

    let _ = fs::remove_dir_all(&dir);
}
