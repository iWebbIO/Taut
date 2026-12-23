use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_trace_diff_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn trace_diff_passes_on_identical_traces_and_catches_route_drift() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let t1 = dir.join("t1.ndjson");
    let t2 = dir.join("t2.ndjson");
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
            "1.8.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    assert!(Command::new(bin)
        .args([
            "run",
            bundle.to_str().unwrap(),
            "--query",
            "refund customer billing invoice and reverse duplicate stripe charge",
            "--trace-out",
            t1.to_str().unwrap(),
        ])
        .status()
        .expect("run t1")
        .success());

    assert!(Command::new(bin)
        .args([
            "run",
            bundle.to_str().unwrap(),
            "--query",
            "investigate production database outage and check cluster error logs",
            "--trace-out",
            t2.to_str().unwrap(),
        ])
        .status()
        .expect("run t2")
        .success());

    // Identical trace passes all gates
    let same = Command::new(bin)
        .args([
            "trace-diff",
            t1.to_str().unwrap(),
            t1.to_str().unwrap(),
            "--max-prompt-delta",
            "0",
            "--fail-on-route-drift",
            "--fail-on-new-escape",
            "--json",
        ])
        .output()
        .expect("diff same");
    assert!(same.status.success());
    let stdout = String::from_utf8(same.stdout).expect("utf8");
    assert!(stdout.contains("\"route_drifted\":false"));
    assert!(stdout.contains("\"delta_prompt_tokens\":0"));
    assert!(stdout.contains("\"passed\":true"));

    // Different routed skill fails --fail-on-route-drift
    let drifted = Command::new(bin)
        .args([
            "trace-diff",
            t1.to_str().unwrap(),
            t2.to_str().unwrap(),
            "--fail-on-route-drift",
            "--json",
        ])
        .output()
        .expect("diff drifted");
    assert!(!drifted.status.success());
    let stderr = String::from_utf8(drifted.stderr).expect("utf8");
    assert!(stderr.contains("\"route_drifted\":true"));
    assert!(stderr.contains("\"passed\":false"));

    let _ = fs::remove_dir_all(&dir);
}
