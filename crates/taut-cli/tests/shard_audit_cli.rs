use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_shard_audit_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn shard_audit_passes_clean_bundle_and_catches_strict_token_limit_violation() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "1.7.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    // Generous thresholds pass under --strict
    let ok = Command::new(bin)
        .args([
            "shard-audit",
            bundle.to_str().unwrap(),
            "--max-shard-tokens",
            "80",
            "--max-dup-ratio",
            "0.75",
            "--strict",
            "--json",
        ])
        .output()
        .expect("run shard-audit ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"idle_context_tokens\":0"));
    assert!(stdout.contains("\"passed\":true"));

    // Very tight token threshold triggers SHARD_OVERSIZED and fails under --strict
    let fail = Command::new(bin)
        .args([
            "shard-audit",
            bundle.to_str().unwrap(),
            "--max-shard-tokens",
            "1",
            "--strict",
            "--json",
        ])
        .output()
        .expect("run shard-audit strict fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("SHARD_OVERSIZED"));

    let _ = fs::remove_dir_all(&dir);
}
