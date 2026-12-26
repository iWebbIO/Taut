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
    let dir = std::env::temp_dir().join(format!("taut_cli_lock_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_lock_generates_deterministic_lockfile_and_detects_source_and_bundle_drift() {
    let dir = temp_dir("integrity");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let src_incident = dir.join("incident_triage.taut.toml");
    let src_billing = dir.join("billing_refund.taut.toml");
    fs::copy(examples.join("incident_triage.taut.toml"), &src_incident).expect("copy incident");
    fs::copy(examples.join("billing_refund.taut.toml"), &src_billing).expect("copy billing");

    let bundle_path = dir.join("ops.taut");
    let lock_a = dir.join("taut_a.lock");
    let lock_b = dir.join("taut_b.lock");

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            src_incident.to_str().expect("incident"),
            src_billing.to_str().expect("billing"),
            "-o",
            bundle_path.to_str().expect("bundle"),
            "--name",
            "ops-lock",
            "--version",
            "0.5.0",
        ])
        .output()
        .expect("compile");
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    // 1. Generate lockfile twice with reversed input order -> byte-identical output
    let gen_a = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "lock",
            src_incident.to_str().expect("incident"),
            src_billing.to_str().expect("billing"),
            "--bundle",
            bundle_path.to_str().expect("bundle"),
            "-o",
            lock_a.to_str().expect("lock_a"),
        ])
        .output()
        .expect("lock gen a");
    assert!(
        gen_a.status.success(),
        "lock gen a failed: {}",
        String::from_utf8_lossy(&gen_a.stderr)
    );
    let gen_a_out = String::from_utf8(gen_a.stdout).expect("utf8");
    assert!(gen_a_out.contains("TAUT LOCKFILE WRITTEN:"));

    let gen_b = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "lock",
            src_billing.to_str().expect("billing"),
            src_incident.to_str().expect("incident"),
            "--bundle",
            bundle_path.to_str().expect("bundle"),
            "-o",
            lock_b.to_str().expect("lock_b"),
            "--json",
        ])
        .output()
        .expect("lock gen b");
    assert!(gen_b.status.success());
    let gen_b_out = String::from_utf8(gen_b.stdout).expect("utf8");
    assert!(gen_b_out.contains(r#""status":"written""#));
    assert!(gen_b_out.contains(r#""sources_pinned":2"#));

    let content_a = fs::read_to_string(&lock_a).expect("read lock_a");
    let content_b = fs::read_to_string(&lock_b).expect("read lock_b");
    assert_eq!(
        content_a, content_b,
        "lockfile output must be deterministic"
    );

    // 2. Verify clean lockfile passes in human & JSON modes
    let check_pass = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "lock",
            "--check",
            lock_a.to_str().expect("lock_a"),
            "--json",
        ])
        .output()
        .expect("lock check pass");
    assert!(
        check_pass.status.success(),
        "lock check failed: {}",
        String::from_utf8_lossy(&check_pass.stderr)
    );
    let cp_out = String::from_utf8(check_pass.stdout).expect("utf8");
    assert!(cp_out.contains(r#""passed":true"#));
    assert!(cp_out.contains(r#""sources_checked":2"#));
    assert!(cp_out.contains(r#""idle_context_tokens":0"#));

    // 3. Mutate a source manifest and a bundle byte -> check fails with both mismatches
    let mut src_text = fs::read_to_string(&src_billing).expect("read billing");
    src_text.push_str("\n# modified\n");
    fs::write(&src_billing, src_text).expect("write modified billing");

    let mut raw_bundle = fs::read(&bundle_path).expect("read bundle");
    let mid = raw_bundle.len() / 2;
    raw_bundle[mid] ^= 0xFF;
    fs::write(&bundle_path, &raw_bundle).expect("write corrupted bundle");

    let check_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "lock",
            "--check",
            lock_a.to_str().expect("lock_a"),
            "--json",
        ])
        .output()
        .expect("lock check fail");
    assert!(!check_fail.status.success());
    let cf_err = String::from_utf8(check_fail.stderr).expect("utf8");
    assert!(cf_err.contains(r#""passed":false"#));
    assert!(cf_err.contains("bundle CRC32 mismatch"));
    assert!(cf_err.contains("bundle SHA-256 mismatch"));
    assert!(cf_err.contains("source SHA-256 mismatch"));

    let _ = fs::remove_dir_all(&dir);
}
