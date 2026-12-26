use std::path::PathBuf;
use std::process::Command;

#[test]
fn lint_triggers_passes_disjoint_examples_and_catches_sparse_and_collisions() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    // Distinct example skills pass strict trigger quality & overlap checks with --min-triggers 1
    let ok = Command::new(bin)
        .args([
            "lint-triggers",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--min-triggers",
            "1",
            "--max-overlap",
            "0.40",
            "--strict",
            "--json",
        ])
        .output()
        .expect("lint-triggers ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"skills_checked\":2"));
    assert!(stdout.contains("\"passed\":true"));

    // Requiring 2 triggers per skill catches TRIGGER_SPARSE under --strict
    let sparse = Command::new(bin)
        .args([
            "lint-triggers",
            m1.to_str().unwrap(),
            "--min-triggers",
            "2",
            "--strict",
            "--json",
        ])
        .output()
        .expect("lint-triggers sparse");
    assert!(!sparse.status.success());
    let sparse_err = String::from_utf8(sparse.stderr).expect("utf8");
    assert!(sparse_err.contains("TRIGGER_SPARSE"));

    // Passing the same manifest twice triggers TRIGGER_CROSS_SKILL_COLLISION under --strict
    let fail = Command::new(bin)
        .args([
            "lint-triggers",
            m1.to_str().unwrap(),
            m1.to_str().unwrap(),
            "--min-triggers",
            "1",
            "--max-overlap",
            "0.40",
            "--strict",
            "--json",
        ])
        .output()
        .expect("lint-triggers collision");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("TRIGGER_CROSS_SKILL_COLLISION"));
}
