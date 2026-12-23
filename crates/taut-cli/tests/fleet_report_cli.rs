use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("taut_fleet_report_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn fleet_report_scans_directory_and_enforces_fleet_budgets() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let b1 = dir.join("incident.taut");
    let b2 = dir.join("billing.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "incident-ops",
            "--version",
            "2.1.0",
            "-o",
            b1.to_str().unwrap(),
        ])
        .status()
        .expect("compile b1")
        .success());

    assert!(Command::new(bin)
        .args([
            "compile",
            m2.to_str().unwrap(),
            "--name",
            "billing-ops",
            "--version",
            "2.1.0",
            "-o",
            b2.to_str().unwrap(),
        ])
        .status()
        .expect("compile b2")
        .success());

    // Directory scan passes generous budget
    let ok = Command::new(bin)
        .args([
            "fleet-report",
            dir.to_str().unwrap(),
            "--max-bytes",
            "65536",
            "--json",
        ])
        .output()
        .expect("fleet-report ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"bundle_count\":2"));
    assert!(stdout.contains("\"all_zero_idle\":true"));
    assert!(stdout.contains("\"passed\":true"));

    // Tight byte cap fails fleet-report
    let fail = Command::new(bin)
        .args([
            "fleet-report",
            dir.to_str().unwrap(),
            "--max-bytes",
            "64",
            "--json",
        ])
        .output()
        .expect("fleet-report fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));

    let _ = fs::remove_dir_all(&dir);
}
