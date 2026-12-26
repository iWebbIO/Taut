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
    let dir = std::env::temp_dir().join(format!("taut_cli_verify_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_verify_enforces_crc32_integrity_and_policy_gates() {
    let dir = temp_dir("policy");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let incident = examples.join("incident_triage.taut.toml");
    let billing = examples.join("billing_refund.taut.toml");
    let bundle_path = dir.join("ops.taut");

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            incident.to_str().expect("incident"),
            billing.to_str().expect("billing"),
            "-o",
            bundle_path.to_str().expect("bundle"),
            "--name",
            "ops-verify",
            "--version",
            "0.4.0",
        ])
        .output()
        .expect("compile");
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    // 1. Default verify + reproducible check passes in human & JSON modes
    let pass_human = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "verify",
            bundle_path.to_str().expect("bundle"),
            "--require-reproducible",
            "--max-shard-tokens",
            "80",
            "--max-tools-per-node",
            "3",
        ])
        .output()
        .expect("verify pass");
    assert!(
        pass_human.status.success(),
        "verify failed: {}",
        String::from_utf8_lossy(&pass_human.stderr)
    );
    let ph_out = String::from_utf8(pass_human.stdout).expect("utf8");
    assert!(ph_out.contains("TAUT VERIFY: PASS"));

    let pass_json = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["verify", bundle_path.to_str().expect("bundle"), "--json"])
        .output()
        .expect("verify json");
    assert!(pass_json.status.success());
    let pj_out = String::from_utf8(pass_json.stdout).expect("utf8");
    assert!(pj_out.contains(r#""passed":true"#));
    assert!(pj_out.contains(r#""crc32_verified":true"#));
    assert!(pj_out.contains(r#""idle_context_tokens":0"#));

    // 2. Restrictive policy fails non-zero with structured JSON violation
    let policy_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "verify",
            bundle_path.to_str().expect("bundle"),
            "--max-bundle-bytes",
            "16",
            "--deny-side-effect",
            "external_irreversible",
            "--json",
        ])
        .output()
        .expect("verify fail");
    assert!(!policy_fail.status.success());
    let pf_err = String::from_utf8(policy_fail.stderr).expect("utf8");
    assert!(pf_err.contains(r#""passed":false"#));
    assert!(pf_err.contains(r#""rule":"max_bundle_bytes""#));
    assert!(pf_err.contains(r#""rule":"deny_side_effect""#));

    // 3. Corrupted single byte fails CRC32 integrity check
    let mut raw = fs::read(&bundle_path).expect("read bundle");
    let mid = raw.len() / 2;
    raw[mid] ^= 0xFF;
    let corrupt_path = dir.join("corrupt.taut");
    fs::write(&corrupt_path, &raw).expect("write corrupt");

    let crc_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["verify", corrupt_path.to_str().expect("corrupt")])
        .output()
        .expect("verify corrupt");
    assert!(!crc_fail.status.success());
    let crc_err = String::from_utf8(crc_fail.stderr).expect("utf8");
    assert!(crc_err.contains("CRC32/integrity verification failed"));

    let _ = fs::remove_dir_all(&dir);
}
