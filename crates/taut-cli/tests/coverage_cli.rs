use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_coverage_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn coverage_measures_hit_nodes_and_enforces_min_node_coverage() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let corpus_full = dir.join("full.toml");
    let corpus_partial = dir.join("partial.toml");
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
            "2.0.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    fs::write(
        &corpus_full,
        "[[cases]]\nquery = \"refund customer billing invoice and reverse duplicate stripe charge\"\n[[cases]]\nquery = \"investigate production database outage and check cluster error logs\"\n",
    )
    .expect("write full");

    fs::write(
        &corpus_partial,
        "[[cases]]\nquery = \"refund customer billing invoice and reverse duplicate stripe charge\"\n",
    )
    .expect("write partial");

    // Full corpus hits both targetable nodes -> 100% coverage passes
    let ok = Command::new(bin)
        .args([
            "coverage",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus_full.to_str().unwrap(),
            "--min-node-coverage",
            "1.0",
            "--json",
        ])
        .output()
        .expect("coverage ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"dead_trigger_count\":0"));

    // Partial corpus leaves 1 node uncovered -> fails --min-node-coverage 1.0
    let fail = Command::new(bin)
        .args([
            "coverage",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus_partial.to_str().unwrap(),
            "--min-node-coverage",
            "1.0",
            "--json",
        ])
        .output()
        .expect("coverage fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));

    let _ = fs::remove_dir_all(&dir);
}
