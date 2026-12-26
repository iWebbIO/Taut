use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_size_report_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn size_report_breaks_down_sections_and_enforces_budget_bytes() {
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
            "1.9.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    // Generous budget passes and reports all sections
    let pass = Command::new(bin)
        .args([
            "size-report",
            bundle.to_str().unwrap(),
            "--budget-bytes",
            "100000",
            "--top",
            "3",
            "--json",
        ])
        .output()
        .expect("size-report pass");
    assert!(pass.status.success());
    let stdout = String::from_utf8(pass.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"vectors\""));
    assert!(stdout.contains("\"shards\""));

    // Tight budget fails cleanly
    let fail = Command::new(bin)
        .args([
            "size-report",
            bundle.to_str().unwrap(),
            "--budget-bytes",
            "100",
            "--json",
        ])
        .output()
        .expect("size-report fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));

    let _ = fs::remove_dir_all(&dir);
}
