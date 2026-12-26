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
    let dir = std::env::temp_dir().join(format!("taut_cli_sim_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_sim_runs_multi_turn_script_verifies_register_isolation_and_policy_blocks() {
    let dir = temp_dir("session");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let billing = examples.join("billing_refund.taut.toml");
    let git = examples.join("git_release.taut.toml");
    let incident = examples.join("incident_triage.taut.toml");
    let suite_path = dir.join("ops-suite.taut");
    let script_path = dir.join("turns.jsonl");
    let policy_script_path = dir.join("policy_turns.jsonl");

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

    let script = concat!(
        "{\"query\": \"refund customer billing invoice and reverse duplicate stripe charge\", \"expect_status\": \"completed\"}\n",
        "{\"query\": \"verify continuous integration build status and publish release tag\", \"expect_status\": \"completed\"}\n",
        "{\"query\": \"investigate production database outage and check cluster error logs\", \"expect_status\": \"completed\"}\n",
        "{\"query\": \"compose a renaissance lute sonata about underwater volcanoes\", \"expect_status\": \"escalated\"}\n"
    );
    fs::write(&script_path, script).expect("write script");

    // 1. JSON mode simulation with escape-rate gate (1/4 = 0.25 <= 0.30).
    let sim = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "sim",
            suite_path.to_str().expect("suite"),
            "--script",
            script_path.to_str().expect("script"),
            "--max-escape-rate",
            "0.30",
            "--json",
        ])
        .output()
        .expect("sim");
    assert!(
        sim.status.success(),
        "sim failed: {}",
        String::from_utf8_lossy(&sim.stderr)
    );
    let stdout = String::from_utf8(sim.stdout).expect("utf8");
    assert!(stdout.contains(r#""passed":true"#));
    assert!(stdout.contains(r#""total_turns":4"#));
    assert!(stdout.contains(r#""completed_turns":3"#));
    assert!(stdout.contains(r#""escalated_turns":1"#));
    assert!(stdout.contains(r#""idle_context_tokens":0"#));
    assert!(stdout.contains(r#""register_isolation_verified":true"#));

    // 2. Policy-blocked turn verification with --deny-side-effect external_irreversible.
    let policy_script = concat!(
        "{\"query\": \"refund customer billing invoice and reverse duplicate stripe charge\", \"expect_status\": \"policy_blocked\"}\n",
        "{\"query\": \"investigate production database outage and check cluster error logs\", \"expect_status\": \"completed\"}\n"
    );
    fs::write(&policy_script_path, policy_script).expect("write policy script");
    let policy_sim = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "sim",
            suite_path.to_str().expect("suite"),
            "--script",
            policy_script_path.to_str().expect("policy script"),
            "--deny-side-effect",
            "external_irreversible",
        ])
        .output()
        .expect("policy sim");
    assert!(
        policy_sim.status.success(),
        "policy sim failed: {}",
        String::from_utf8_lossy(&policy_sim.stderr)
    );
    let policy_stdout = String::from_utf8(policy_sim.stdout).expect("utf8");
    assert!(policy_stdout.contains("TAUT MULTI-TURN SIMULATION: PASS"));
    assert!(policy_stdout.contains("policy_blocked=1"));

    // 3. Stricter --max-escape-rate (0.10) fails the 4-turn script (0.25 > 0.10).
    let strict_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "sim",
            suite_path.to_str().expect("suite"),
            "--script",
            script_path.to_str().expect("script"),
            "--max-escape-rate",
            "0.10",
        ])
        .output()
        .expect("strict sim");
    assert!(!strict_fail.status.success());

    let _ = fs::remove_dir_all(&dir);
}
