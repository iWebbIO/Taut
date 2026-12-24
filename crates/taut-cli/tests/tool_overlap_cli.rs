use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("taut_tool_overlap_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn tool_overlap_detects_shared_identical_tools_across_bundles() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let b1 = dir.join("incident.taut");
    let b2 = dir.join("combined.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "incident-only",
            "--version",
            "1.0.0",
            "-o",
            b1.to_str().unwrap(),
        ])
        .status()
        .expect("compile b1")
        .success());

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "2.4.0",
            "-o",
            b2.to_str().unwrap(),
        ])
        .status()
        .expect("compile b2")
        .success());

    let out = Command::new(bin)
        .args([
            "tool-overlap",
            b1.to_str().unwrap(),
            b2.to_str().unwrap(),
            "--fail-on-conflict",
            "--json",
        ])
        .output()
        .expect("tool-overlap");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"conflict_count\":0"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    let _ = fs::remove_dir_all(&dir);
}
