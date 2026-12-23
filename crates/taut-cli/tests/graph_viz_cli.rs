use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_graph_viz_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn graph_viz_renders_mermaid_and_dot_topologies() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let dot_file = dir.join("graph.dot");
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
            "1.9.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    // Mermaid output on stdout
    let mmd = Command::new(bin)
        .args(["graph-viz", bundle.to_str().unwrap(), "--format", "mermaid"])
        .output()
        .expect("graph-viz mermaid");
    assert!(mmd.status.success());
    let stdout = String::from_utf8(mmd.stdout).expect("utf8");
    assert!(stdout.contains("flowchart TD"));
    assert!(stdout.contains("START((entry)) -->"));

    // DOT output written to file
    let dot = Command::new(bin)
        .args([
            "graph-viz",
            bundle.to_str().unwrap(),
            "--format",
            "dot",
            "-o",
            dot_file.to_str().unwrap(),
        ])
        .output()
        .expect("graph-viz dot");
    assert!(dot.status.success());
    let dot_content = fs::read_to_string(&dot_file).expect("read dot");
    assert!(dot_content.contains("digraph taut_graph"));
    assert!(dot_content.contains("START -> N"));

    let _ = fs::remove_dir_all(&dir);
}
