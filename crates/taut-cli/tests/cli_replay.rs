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
    let dir = std::env::temp_dir().join(format!("taut_cli_replay_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_replay_verifies_identical_trace_and_catches_routing_divergence() {
    let dir = temp_dir("verify");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let incident = examples.join("incident_triage.taut.toml");
    let billing = examples.join("billing_refund.taut.toml");
    let bundle_path = dir.join("ops.taut");
    let trace_path = dir.join("baseline.ndjson");

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            incident.to_str().expect("incident"),
            billing.to_str().expect("billing"),
            "-o",
            bundle_path.to_str().expect("bundle"),
            "--name",
            "ops-replay",
            "--version",
            "0.3.0",
        ])
        .output()
        .expect("compile");
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let query = "investigate production database outage and check cluster error logs";
    let run = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "run",
            bundle_path.to_str().expect("bundle"),
            "--query",
            query,
            "--trace-out",
            trace_path.to_str().expect("trace"),
        ])
        .output()
        .expect("run");
    assert!(
        run.status.success(),
        "run failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(trace_path.exists());

    // 1. Replaying the same query passes in human and JSON modes
    let pass_human = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "replay",
            bundle_path.to_str().expect("bundle"),
            "--trace",
            trace_path.to_str().expect("trace"),
            "--query",
            query,
            "--require-same-bundle",
        ])
        .output()
        .expect("replay pass human");
    assert!(
        pass_human.status.success(),
        "replay pass failed: {}",
        String::from_utf8_lossy(&pass_human.stderr)
    );
    let ph_out = String::from_utf8(pass_human.stdout).expect("utf8");
    assert!(ph_out.contains("TAUT TRACE REPLAY: PASS"));

    let pass_json = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "replay",
            bundle_path.to_str().expect("bundle"),
            "--trace",
            trace_path.to_str().expect("trace"),
            "--query",
            query,
            "--json",
        ])
        .output()
        .expect("replay pass json");
    assert!(pass_json.status.success());
    let pj_out = String::from_utf8(pass_json.stdout).expect("utf8");
    assert!(pj_out.contains(r#""passed":true"#));
    assert!(pj_out.contains(r#""idle_context_tokens":0"#));
    assert!(pj_out.contains(r#""routing_llm_tokens":0"#));

    // 2. Replaying a different-skill query against the incident baseline fails with routing mismatch
    let diverge = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "replay",
            bundle_path.to_str().expect("bundle"),
            "--trace",
            trace_path.to_str().expect("trace"),
            "--query",
            "refund customer billing invoice and reverse duplicate stripe charge",
            "--json",
        ])
        .output()
        .expect("replay diverge");
    assert!(!diverge.status.success());
    let div_err = String::from_utf8(diverge.stderr).expect("utf8");
    assert!(div_err.contains(r#""passed":false"#));
    assert!(div_err.contains(r#""category":"routing""#));

    let _ = fs::remove_dir_all(&dir);
}
