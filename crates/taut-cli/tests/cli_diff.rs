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
    let dir = std::env::temp_dir().join(format!("taut_cli_diff_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_diff_detects_identical_and_changed_bundles_in_human_and_json_modes() {
    let dir = temp_dir("semantic");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let incident = examples.join("incident_triage.taut.toml");
    let billing = examples.join("billing_refund.taut.toml");

    let bundle_v1 = dir.join("v1.taut");
    let bundle_v2 = dir.join("v2.taut");

    let c1 = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            incident.to_str().expect("incident"),
            "-o",
            bundle_v1.to_str().expect("v1"),
            "--name",
            "ops-suite",
            "--version",
            "0.1.0",
        ])
        .output()
        .expect("compile v1");
    assert!(
        c1.status.success(),
        "compile v1 failed: {}",
        String::from_utf8_lossy(&c1.stderr)
    );

    let c2 = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            incident.to_str().expect("incident"),
            billing.to_str().expect("billing"),
            "-o",
            bundle_v2.to_str().expect("v2"),
            "--name",
            "ops-suite",
            "--version",
            "0.2.0",
        ])
        .output()
        .expect("compile v2");
    assert!(
        c2.status.success(),
        "compile v2 failed: {}",
        String::from_utf8_lossy(&c2.stderr)
    );

    // Identical comparison
    let same = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "diff",
            bundle_v1.to_str().expect("v1"),
            bundle_v1.to_str().expect("v1"),
        ])
        .output()
        .expect("diff identical");
    assert!(same.status.success());
    let same_out = String::from_utf8(same.stdout).expect("utf8");
    assert!(same_out.contains("Status: IDENTICAL"));

    // Changed comparison (human)
    let changed = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "diff",
            bundle_v1.to_str().expect("v1"),
            bundle_v2.to_str().expect("v2"),
        ])
        .output()
        .expect("diff changed");
    assert!(changed.status.success());
    let changed_out = String::from_utf8(changed.stdout).expect("utf8");
    assert!(changed_out.contains("Status: CHANGED"));
    assert!(changed_out.contains("ops-suite (v0.1.0) -> ops-suite (v0.2.0)"));
    assert!(changed_out.contains("+ skills: billing_refund"));

    // Changed comparison (JSON)
    let json = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "diff",
            bundle_v1.to_str().expect("v1"),
            bundle_v2.to_str().expect("v2"),
            "--json",
        ])
        .output()
        .expect("diff json");
    assert!(json.status.success());
    let json_out = String::from_utf8(json.stdout).expect("utf8");
    assert!(json_out.contains(r#""has_changes":true"#));
    assert!(json_out.contains(r#""idle_context_tokens":0"#));
    assert!(json_out.contains(r#""skills_added":["billing_refund"]"#));

    // Missing second argument must fail cleanly
    let bad = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["diff", bundle_v1.to_str().expect("v1")])
        .output()
        .expect("diff missing arg");
    assert!(!bad.status.success());

    let _ = fs::remove_dir_all(&dir);
}
