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
    let dir = std::env::temp_dir().join(format!("taut_cli_sign_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_sign_and_verify_hmac_signature_end_to_end() {
    let dir = temp_dir("hmac");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let billing = examples.join("billing_refund.taut.toml");
    let bundle_path = dir.join("billing.taut");
    let sig_path = dir.join("billing.taut.sig");
    let key_path = dir.join("signing.key");
    let wrong_key_path = dir.join("wrong.key");

    fs::write(&key_path, "ci-release-hmac-key-2026\n").expect("write key");
    fs::write(&wrong_key_path, "wrong-hmac-key\n").expect("write wrong key");

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            billing.to_str().expect("billing"),
            "-o",
            bundle_path.to_str().expect("bundle"),
            "--name",
            "billing-signed",
            "--version",
            "0.7.0",
        ])
        .output()
        .expect("compile");
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    // 1. Sign bundle with --key-file
    let sign = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "sign",
            bundle_path.to_str().expect("bundle"),
            "--key-file",
            key_path.to_str().expect("key"),
            "--key-id",
            "prod-2026",
            "--signer",
            "release-ci",
            "--json",
        ])
        .output()
        .expect("sign");
    assert!(
        sign.status.success(),
        "sign failed: {}",
        String::from_utf8_lossy(&sign.stderr)
    );
    assert!(
        sig_path.exists(),
        "default .taut.sig file should be created"
    );
    let sign_stdout = String::from_utf8(sign.stdout).expect("utf8");
    assert!(sign_stdout.contains(r#""status":"signed""#));
    assert!(sign_stdout.contains(r#""key_id":"prod-2026""#));

    // 2. Verify with matching --hmac-key-file succeeds
    let verify_ok = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "verify",
            bundle_path.to_str().expect("bundle"),
            "--hmac-key-file",
            key_path.to_str().expect("key"),
            "--json",
        ])
        .output()
        .expect("verify ok");
    assert!(
        verify_ok.status.success(),
        "verify ok failed: {}",
        String::from_utf8_lossy(&verify_ok.stderr)
    );
    let verify_stdout = String::from_utf8(verify_ok.stdout).expect("utf8");
    assert!(verify_stdout.contains(r#""passed":true"#));
    assert!(verify_stdout.contains(r#""signature_verified":true"#));

    // 3. Verify with matching --hmac-key-env succeeds
    let verify_env = Command::new(env!("CARGO_BIN_EXE_taut"))
        .env("TAUT_TEST_HMAC_KEY", "ci-release-hmac-key-2026")
        .args([
            "verify",
            bundle_path.to_str().expect("bundle"),
            "--hmac-key-env",
            "TAUT_TEST_HMAC_KEY",
        ])
        .output()
        .expect("verify env");
    assert!(
        verify_env.status.success(),
        "verify env failed: {}",
        String::from_utf8_lossy(&verify_env.stderr)
    );

    // 4. Verify with wrong key fails
    let verify_wrong = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "verify",
            bundle_path.to_str().expect("bundle"),
            "--hmac-key-file",
            wrong_key_path.to_str().expect("wrong key"),
        ])
        .output()
        .expect("verify wrong");
    assert!(!verify_wrong.status.success());
    let wrong_stderr = String::from_utf8(verify_wrong.stderr).expect("utf8");
    assert!(wrong_stderr.contains("hmac_signature"));

    // 5. Tampering with .taut.sig metadata fails verification
    let orig_sig = fs::read_to_string(&sig_path).expect("read sig");
    fs::write(&sig_path, orig_sig.replace("release-ci", "tampered-ci")).expect("tamper sig");
    let verify_tampered = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "verify",
            bundle_path.to_str().expect("bundle"),
            "--hmac-key-file",
            key_path.to_str().expect("key"),
        ])
        .output()
        .expect("verify tampered");
    assert!(!verify_tampered.status.success());

    let _ = fs::remove_dir_all(&dir);
}
