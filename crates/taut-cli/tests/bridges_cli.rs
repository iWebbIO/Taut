use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_bridges_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn bridges_audits_compiled_bundle_in_json_and_text() {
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
            "3.6.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let out_json = Command::new(bin)
        .args(["bridges", bundle.to_str().unwrap(), "--json"])
        .output()
        .expect("bridges --json");
    assert!(out_json.status.success());
    let stdout_json = String::from_utf8(out_json.stdout).expect("utf8");
    assert!(stdout_json.contains("\"idle_context_tokens\":0"));
    assert!(stdout_json.contains("\"bridges\":"));
    assert!(stdout_json.contains("\"articulation_points\":"));
    assert!(stdout_json.contains("\"connected_components\":"));

    let out_text = Command::new(bin)
        .args(["bridges", bundle.to_str().unwrap()])
        .output()
        .expect("bridges text");
    assert!(out_text.status.success());
    let stdout_text = String::from_utf8(out_text.stdout).expect("utf8");
    assert!(stdout_text.contains("taut bridges:"));
    assert!(stdout_text.contains("idle_tokens=0"));

    let _ = fs::remove_dir_all(&dir);
}
