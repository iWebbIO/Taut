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
    let dir = std::env::temp_dir().join(format!("taut_cli_profile_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_profile_reports_section_breakdown_heaviest_entities_and_headroom() {
    let dir = temp_dir("bytes");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let billing = examples.join("billing_refund.taut.toml");
    let git = examples.join("git_release.taut.toml");
    let incident = examples.join("incident_triage.taut.toml");
    let suite_path = dir.join("ops-suite.taut");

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
            "0.8.0",
        ])
        .output()
        .expect("compile");
    assert!(compile.status.success());

    let human = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["profile", suite_path.to_str().expect("suite"), "--top", "3"])
        .output()
        .expect("profile human");
    assert!(
        human.status.success(),
        "profile failed: {}",
        String::from_utf8_lossy(&human.stderr)
    );
    let human_stdout = String::from_utf8(human.stdout).expect("utf8");
    assert!(human_stdout.contains("TAUT PROFILE: ops-suite v0.8.0"));
    assert!(human_stdout.contains("Optimization Headroom:"));
    assert!(human_stdout.contains("Heaviest Shards"));
    assert!(human_stdout.contains("Heaviest Tools"));

    let json = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["profile", suite_path.to_str().expect("suite"), "--json"])
        .output()
        .expect("profile json");
    assert!(json.status.success());
    let json_stdout = String::from_utf8(json.stdout).expect("utf8");
    assert!(json_stdout.contains(r#""bundle_name":"ops-suite""#));
    assert!(json_stdout.contains(r#""idle_context_tokens":0"#));
    assert!(json_stdout.contains(r#""reclaimable_bytes":0"#));

    let _ = fs::remove_dir_all(&dir);
}
