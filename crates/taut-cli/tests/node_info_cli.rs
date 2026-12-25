use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_node_info_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn node_info_inspects_existing_node_and_errors_on_missing() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "2.9.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let ok = Command::new(bin)
        .args([
            "node-info",
            bundle.to_str().unwrap(),
            "--node",
            "1",
            "--json",
        ])
        .output()
        .expect("node-info ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"node_id\":1"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    let missing = Command::new(bin)
        .args(["node-info", bundle.to_str().unwrap(), "--node", "9999"])
        .output()
        .expect("node-info missing");
    assert!(!missing.status.success());

    let _ = fs::remove_dir_all(&dir);
}
