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
    let dir = std::env::temp_dir().join(format!("taut_cli_run_policy_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_run_enforces_deny_side_effect_and_allow_tool_and_writes_policy_trace() {
    let dir = temp_dir("guard");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let billing = examples.join("billing_refund.taut.toml");
    let bundle_path = dir.join("billing.taut");
    let trace_path = dir.join("blocked.ndjson");

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            billing.to_str().expect("billing"),
            "-o",
            bundle_path.to_str().expect("bundle"),
            "--name",
            "billing-guard",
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

    // Denying external_irreversible blocks submit_refund and writes the structured trace
    let blocked = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "run",
            bundle_path.to_str().expect("bundle"),
            "--query",
            "refund customer billing invoice and reverse duplicate stripe charge",
            "--deny-side-effect",
            "external_irreversible",
            "--trace-out",
            trace_path.to_str().expect("trace"),
        ])
        .output()
        .expect("run blocked");
    assert!(!blocked.status.success());
    let stderr = String::from_utf8(blocked.stderr).expect("utf8");
    assert!(stderr.contains("external_irreversible"));
    let trace_text = fs::read_to_string(&trace_path).expect("read blocked trace");
    assert!(trace_text.contains(r#""event":"tool_policy_blocked""#));

    // Explicit allowlist containing both billing tools succeeds
    let allowed = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "run",
            bundle_path.to_str().expect("bundle"),
            "--query",
            "refund customer billing invoice and reverse duplicate stripe charge",
            "--allow-tool",
            "billing_refund::lookup_invoice",
            "--allow-tool",
            "billing_refund::submit_refund",
        ])
        .output()
        .expect("run allowed");
    assert!(
        allowed.status.success(),
        "allowlisted run failed: {}",
        String::from_utf8_lossy(&allowed.stderr)
    );

    let _ = fs::remove_dir_all(&dir);
}
