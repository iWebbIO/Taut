use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "taut_compliance_gate_{label}_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn compliance_gate_passes_default_and_blocks_irreversible_when_forbidden() {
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
            "2.4.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    // Default enterprise thresholds pass
    let ok = Command::new(bin)
        .args([
            "compliance-gate",
            bundle.to_str().unwrap(),
            "--max-shard-tokens",
            "512",
            "--max-retries",
            "5",
            "--json",
        ])
        .output()
        .expect("compliance-gate ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"passed_checks\":5"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    // Forbidding irreversible tools fails cleanly
    let fail = Command::new(bin)
        .args([
            "compliance-gate",
            bundle.to_str().unwrap(),
            "--forbid-irreversible",
            "--json",
        ])
        .output()
        .expect("compliance-gate fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));
    assert!(stderr.contains("IRREVERSIBLE_POLICY"));

    let _ = fs::remove_dir_all(&dir);
}
