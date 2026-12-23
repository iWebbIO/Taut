use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("taut_escape_audit_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn escape_audit_enforces_retry_and_confidence_bounds() {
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
            "2.2.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    // Default bounds pass
    let ok = Command::new(bin)
        .args([
            "escape-audit",
            bundle.to_str().unwrap(),
            "--max-retries",
            "5",
            "--min-confidence",
            "0.2",
            "--json",
        ])
        .output()
        .expect("escape-audit ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    // Impossible confidence floor 0.99 fails
    let fail = Command::new(bin)
        .args([
            "escape-audit",
            bundle.to_str().unwrap(),
            "--min-confidence",
            "0.99",
            "--json",
        ])
        .output()
        .expect("escape-audit fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));
    assert!(stderr.contains("CONFIDENCE_FLOOR_LOW"));

    let _ = fs::remove_dir_all(&dir);
}
