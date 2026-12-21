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
    let dir = std::env::temp_dir().join(format!("taut_cli_explain_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_explain_route_reports_bucket_attributions_and_tuning_hints() {
    let dir = temp_dir("route");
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

    // 1. Human mode on matched query
    let matched = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "explain-route",
            suite_path.to_str().expect("suite"),
            "--query",
            "refund customer billing invoice and reverse duplicate stripe charge",
            "--top-k",
            "3",
            "--top-buckets",
            "4",
        ])
        .output()
        .expect("explain matched");
    assert!(
        matched.status.success(),
        "explain-route failed: {}",
        String::from_utf8_lossy(&matched.stderr)
    );
    let human_out = String::from_utf8(matched.stdout).expect("utf8");
    assert!(human_out.contains("TAUT EXPLAIN-ROUTE: MATCHED"));
    assert!(human_out.contains("buckets:"));
    assert!(human_out.contains("billing_refund::lookup_invoice"));

    // 2. JSON mode on out-of-domain query
    let escaped = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "explain-route",
            suite_path.to_str().expect("suite"),
            "--query",
            "compose a renaissance lute sonata about underwater volcanoes",
            "--json",
        ])
        .output()
        .expect("explain escaped");
    assert!(escaped.status.success());
    let json_out = String::from_utf8(escaped.stdout).expect("utf8");
    assert!(json_out.contains(r#""decision":"escape_hatch""#));
    assert!(json_out.contains(r#""routing_llm_tokens":0"#));
    assert!(json_out.contains(r#""idle_context_tokens":0"#));

    let _ = fs::remove_dir_all(&dir);
}
