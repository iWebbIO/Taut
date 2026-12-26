use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn taut_bin() -> &'static str {
    env!("CARGO_BIN_EXE_taut")
}

fn temp_file(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!("taut_cli_release_check_{nanos}_{name}"))
}

#[test]
fn cli_release_check_chains_doctor_lock_sig_compat_and_corpus_gates() {
    let bundle = temp_file("release_v1.taut");
    let lockfile = temp_file("taut.lock");
    let key_file = temp_file("signing.key");
    let sig_file = temp_file("release_v1.taut.sig");
    let corpus_file = temp_file("eval.tsv");

    fs::write(&key_file, "super-secret-release-signing-key-2026").expect("write key");

    // 1. Compile 3-skill reference bundle
    let compile_out = Command::new(taut_bin())
        .args([
            "compile",
            "../../examples/multi-skill/incident_triage.taut.toml",
            "../../examples/multi-skill/billing_refund.taut.toml",
            "../../examples/multi-skill/git_release.taut.toml",
            "-o",
            bundle.to_str().expect("utf8"),
            "--name",
            "workspace-ops",
            "--version",
            "1.0.0",
        ])
        .output()
        .expect("compile");
    assert!(
        compile_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&compile_out.stderr)
    );

    // 2. Generate lockfile
    let lock_out = Command::new(taut_bin())
        .args([
            "lock",
            "../../examples/multi-skill/incident_triage.taut.toml",
            "../../examples/multi-skill/billing_refund.taut.toml",
            "../../examples/multi-skill/git_release.taut.toml",
            "--bundle",
            bundle.to_str().expect("utf8"),
            "-o",
            lockfile.to_str().expect("utf8"),
        ])
        .output()
        .expect("lock");
    assert!(
        lock_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&lock_out.stderr)
    );

    // 3. Sign bundle
    let sign_out = Command::new(taut_bin())
        .args([
            "sign",
            bundle.to_str().expect("utf8"),
            "--key-file",
            key_file.to_str().expect("utf8"),
            "--key-id",
            "rel-1",
            "--signer",
            "release-ci",
            "-o",
            sig_file.to_str().expect("utf8"),
        ])
        .output()
        .expect("sign");
    assert!(
        sign_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&sign_out.stderr)
    );

    // 4. Generate offline evaluation corpus
    let corpus_out = Command::new(taut_bin())
        .args([
            "gen-corpus",
            bundle.to_str().expect("utf8"),
            "--manifest",
            "../../examples/multi-skill/incident_triage.taut.toml",
            "--manifest",
            "../../examples/multi-skill/billing_refund.taut.toml",
            "--manifest",
            "../../examples/multi-skill/git_release.taut.toml",
            "-o",
            corpus_file.to_str().expect("utf8"),
        ])
        .output()
        .expect("gen-corpus");
    assert!(
        corpus_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&corpus_out.stderr)
    );

    // 5. Run full 4-gate `taut release-check` -> must PASS
    let rel_pass = Command::new(taut_bin())
        .args([
            "release-check",
            bundle.to_str().expect("utf8"),
            "--lock",
            lockfile.to_str().expect("utf8"),
            "--baseline",
            bundle.to_str().expect("utf8"),
            "--corpus",
            corpus_file.to_str().expect("utf8"),
            "--min-accuracy",
            "0.95",
            "--sig",
            sig_file.to_str().expect("utf8"),
            "--hmac-key-file",
            key_file.to_str().expect("utf8"),
            "--strict",
            "--json",
        ])
        .output()
        .expect("release-check pass");
    assert!(
        rel_pass.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&rel_pass.stdout),
        String::from_utf8_lossy(&rel_pass.stderr)
    );
    let pass_json = String::from_utf8_lossy(&rel_pass.stdout);
    assert!(pass_json.contains("\"passed\":true"));
    assert!(pass_json.contains("\"gates_run\":4"));
    assert!(pass_json.contains("\"gates_passed\":4"));
    assert!(pass_json.contains("\"gates_failed\":0"));

    // 6. Failure case: impossible --max-bundle-bytes 16 must fail cleanly with JSON verdict
    let rel_fail = Command::new(taut_bin())
        .args([
            "release-check",
            bundle.to_str().expect("utf8"),
            "--max-bundle-bytes",
            "16",
            "--json",
        ])
        .output()
        .expect("release-check fail");
    assert!(!rel_fail.status.success());
    let fail_stderr = String::from_utf8_lossy(&rel_fail.stderr);
    assert!(fail_stderr.contains("\"passed\":false"));
    assert!(fail_stderr.contains("\"gates_failed\":1"));

    let _ = fs::remove_file(&bundle);
    let _ = fs::remove_file(&lockfile);
    let _ = fs::remove_file(&key_file);
    let _ = fs::remove_file(&sig_file);
    let _ = fs::remove_file(&corpus_file);
}
