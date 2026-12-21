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
    let dir = std::env::temp_dir().join(format!("taut_cli_doctor_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_doctor_runs_full_health_suite_including_hmac_signature_and_caps() {
    let dir = temp_dir("health");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let billing = examples.join("billing_refund.taut.toml");
    let git = examples.join("git_release.taut.toml");
    let incident = examples.join("incident_triage.taut.toml");
    let suite_path = dir.join("ops-suite.taut");
    let key_path = dir.join("doctor.key");
    let wrong_key_path = dir.join("wrong.key");
    fs::write(&key_path, "doctor-hmac-secret\n").expect("write key");
    fs::write(&wrong_key_path, "wrong-secret\n").expect("write wrong key");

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

    let sign = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "sign",
            suite_path.to_str().expect("suite"),
            "--key-file",
            key_path.to_str().expect("key"),
            "--signer",
            "ci-doctor",
        ])
        .output()
        .expect("sign");
    assert!(sign.status.success());

    // 1. Healthy signed bundle passes in --strict --json mode.
    let ok = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "doctor",
            suite_path.to_str().expect("suite"),
            "--hmac-key-file",
            key_path.to_str().expect("key"),
            "--strict",
            "--json",
        ])
        .output()
        .expect("doctor ok");
    assert!(
        ok.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let json_stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(json_stdout.contains(r#""healthy":true"#));
    assert!(json_stdout.contains(r#""pass_count":8"#));
    assert!(json_stdout.contains(r#""idle_context_tokens":0"#));

    // 2. Wrong HMAC key fails doctor with non-zero exit code.
    let bad_sig = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "doctor",
            suite_path.to_str().expect("suite"),
            "--hmac-key-file",
            wrong_key_path.to_str().expect("wrong key"),
        ])
        .output()
        .expect("doctor bad sig");
    assert!(!bad_sig.status.success());
    let stderr = String::from_utf8(bad_sig.stderr).expect("utf8");
    assert!(stderr.contains("TAUT DOCTOR: UNHEALTHY"));
    assert!(stderr.contains("hmac_signature"));

    // 3. Impossible size cap fails doctor.
    let bad_cap = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "doctor",
            suite_path.to_str().expect("suite"),
            "--max-bundle-bytes",
            "16",
        ])
        .output()
        .expect("doctor bad cap");
    assert!(!bad_cap.status.success());

    let _ = fs::remove_dir_all(&dir);
}
