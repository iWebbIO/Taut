use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_path_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn path_computes_shortest_path_and_errors_on_unknown_node() {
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
            "3.1.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let self_path = Command::new(bin)
        .args([
            "path",
            bundle.to_str().unwrap(),
            "--from",
            "1",
            "--to",
            "1",
            "--json",
        ])
        .output()
        .expect("path self");
    assert!(self_path.status.success());
    let stdout = String::from_utf8(self_path.stdout).expect("utf8");
    assert!(stdout.contains("\"reachable\":true"));
    assert!(stdout.contains("\"hops\":0"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    let missing = Command::new(bin)
        .args([
            "path",
            bundle.to_str().unwrap(),
            "--from",
            "1",
            "--to",
            "9999",
        ])
        .output()
        .expect("path missing");
    assert!(!missing.status.success());

    let _ = fs::remove_dir_all(&dir);
}
