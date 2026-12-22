use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_trace_viz_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn trace_viz_renders_ascii_mermaid_and_html_from_runtime_trace() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let trace_file = dir.join("run.ndjson");
    let html_file = dir.join("trace.html");

    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "1.6.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    assert!(Command::new(bin)
        .args([
            "run",
            bundle.to_str().unwrap(),
            "--query",
            "refund customer billing invoice and reverse duplicate stripe charge",
            "--trace-out",
            trace_file.to_str().unwrap(),
        ])
        .status()
        .expect("run")
        .success());

    // ASCII
    let ascii = Command::new(bin)
        .args([
            "trace-viz",
            trace_file.to_str().unwrap(),
            "--format",
            "ascii",
        ])
        .output()
        .expect("ascii");
    assert!(ascii.status.success());
    let ascii_out = String::from_utf8(ascii.stdout).expect("utf8");
    assert!(ascii_out.contains("taut trace-viz: bundle=workspace-ops"));
    assert!(ascii_out.contains("idle_tokens=0"));
    assert!(ascii_out.contains("routing_llm_tokens=0"));
    assert!(ascii_out.contains("NODE"));

    // Mermaid
    let mmd = Command::new(bin)
        .args([
            "trace-viz",
            trace_file.to_str().unwrap(),
            "--format",
            "mermaid",
        ])
        .output()
        .expect("mermaid");
    assert!(mmd.status.success());
    let mmd_out = String::from_utf8(mmd.stdout).expect("utf8");
    assert!(mmd_out.starts_with("sequenceDiagram"));
    assert!(mmd_out.contains("participant Harness"));

    // HTML to file
    let html = Command::new(bin)
        .args([
            "trace-viz",
            trace_file.to_str().unwrap(),
            "--format",
            "html",
            "-o",
            html_file.to_str().unwrap(),
        ])
        .output()
        .expect("html");
    assert!(html.status.success());
    let html_text = fs::read_to_string(&html_file).expect("read html");
    assert!(html_text.contains("<!DOCTYPE html>"));
    assert!(html_text.contains("Taut Execution Trace: workspace-ops"));

    let _ = fs::remove_dir_all(&dir);
}
