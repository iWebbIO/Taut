use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_changelog_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn changelog_emits_markdown_json_and_gates_breaking_changes() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let v1 = dir.join("v1.taut");
    let v2 = dir.join("v2.taut");
    let md_out = dir.join("CHANGELOG.md");

    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    // v1 has 1 skill, v2 has 2 skills (non-breaking addition)
    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "ops",
            "--version",
            "1.0.0",
            "-o",
            v1.to_str().unwrap(),
        ])
        .status()
        .expect("compile v1")
        .success());
    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "ops",
            "--version",
            "1.1.0",
            "-o",
            v2.to_str().unwrap(),
        ])
        .status()
        .expect("compile v2")
        .success());

    // Additive upgrade passes --fail-on-breaking
    let add_out = Command::new(bin)
        .args([
            "changelog",
            v1.to_str().unwrap(),
            v2.to_str().unwrap(),
            "--fail-on-breaking",
            "-o",
            md_out.to_str().unwrap(),
        ])
        .output()
        .expect("changelog add");
    assert!(add_out.status.success());
    let md = fs::read_to_string(&md_out).expect("read md");
    assert!(md.contains("`ops@1.0.0` -> `ops@1.1.0`"));
    assert!(md.contains("Idle context: 0 tokens"));
    assert!(md.contains("### Tools"));

    // Reverse diff (v2 -> v1) removes tools/nodes and fails --fail-on-breaking
    let break_out = Command::new(bin)
        .args([
            "changelog",
            v2.to_str().unwrap(),
            v1.to_str().unwrap(),
            "--json",
            "--fail-on-breaking",
        ])
        .output()
        .expect("changelog break");
    assert!(!break_out.status.success());
    let err_json = String::from_utf8(break_out.stderr).expect("utf8");
    assert!(err_json.contains("\"breaking_changes\":[\"removed"));

    let _ = fs::remove_dir_all(&dir);
}
