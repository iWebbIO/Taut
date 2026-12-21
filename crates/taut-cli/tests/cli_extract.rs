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
    let dir = std::env::temp_dir().join(format!("taut_cli_extract_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_extract_by_skill_entry_node_and_split_dir_passes_verify_and_routes() {
    let dir = temp_dir("multi");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let billing = examples.join("billing_refund.taut.toml");
    let git = examples.join("git_release.taut.toml");
    let incident = examples.join("incident_triage.taut.toml");
    let suite_path = dir.join("ops-suite.taut");
    let billing_only_path = dir.join("billing-only.taut");
    let split_dir = dir.join("split");

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            billing.to_str().expect("billing"),
            git.to_str().expect("git"),
            incident.to_str().expect("incident"),
            "-o",
            suite_path.to_str().expect("suite"),
            "--name",
            "ops-suite",
            "--version",
            "0.6.0",
        ])
        .output()
        .expect("compile");
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    // 1. Extract a single skill by name in JSON mode.
    let extract = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "extract",
            suite_path.to_str().expect("suite"),
            "--skill",
            "billing_refund",
            "-o",
            billing_only_path.to_str().expect("out"),
            "--json",
        ])
        .output()
        .expect("extract");
    assert!(
        extract.status.success(),
        "extract failed: {}",
        String::from_utf8_lossy(&extract.stderr)
    );
    let extract_stdout = String::from_utf8(extract.stdout).expect("utf8");
    assert!(extract_stdout.contains(r#""status":"written""#));
    assert!(extract_stdout.contains(r#""bundle_name":"billing_refund""#));
    assert!(extract_stdout.contains(r#""nodes_after":2"#));

    // Verify extracted bundle passes `taut verify` and routes billing queries cleanly.
    let verify = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["verify", billing_only_path.to_str().expect("out")])
        .output()
        .expect("verify");
    assert!(
        verify.status.success(),
        "verify failed: {}",
        String::from_utf8_lossy(&verify.stderr)
    );

    let route = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "route",
            billing_only_path.to_str().expect("out"),
            "--query",
            "refund customer billing invoice and reverse duplicate stripe charge",
        ])
        .output()
        .expect("route");
    assert!(
        route.status.success(),
        "route failed: {}",
        String::from_utf8_lossy(&route.stderr)
    );
    let route_stdout = String::from_utf8(route.stdout).expect("utf8");
    assert!(route_stdout.contains("MATCHED"));

    // 2. Split entire multi-skill bundle into standalone bundles per skill.
    let split = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "extract",
            suite_path.to_str().expect("suite"),
            "--split-dir",
            split_dir.to_str().expect("split dir"),
        ])
        .output()
        .expect("split");
    assert!(
        split.status.success(),
        "split failed: {}",
        String::from_utf8_lossy(&split.stderr)
    );
    for skill in ["billing_refund", "git_release", "incident_triage"] {
        let split_file = split_dir.join(format!("{skill}.taut"));
        assert!(split_file.exists(), "missing split file for {skill}");
        let v = Command::new(env!("CARGO_BIN_EXE_taut"))
            .args(["verify", split_file.to_str().expect("split file")])
            .output()
            .expect("verify split");
        assert!(
            v.status.success(),
            "verify split failed for {skill}: {}",
            String::from_utf8_lossy(&v.stderr)
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
