use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_perf_gate_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn perf_gate_benchmarks_routing_and_enforces_size_budget() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let corpus = dir.join("queries.txt");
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
            "2.3.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    fs::write(
        &corpus,
        "sev1 outage in production\nrefund duplicate invoice charge\ncheck billing ledger\n",
    )
    .expect("write corpus");

    // Generous latency & size budgets pass
    let ok = Command::new(bin)
        .args([
            "perf-gate",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus.to_str().unwrap(),
            "--iterations",
            "3",
            "--max-p99-us",
            "500000",
            "--max-bundle-kb",
            "64",
            "--json",
        ])
        .output()
        .expect("perf-gate ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"sample_count\":9"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    // Impossible 0 KiB cap fails deterministically
    let fail = Command::new(bin)
        .args([
            "perf-gate",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus.to_str().unwrap(),
            "--iterations",
            "2",
            "--max-bundle-kb",
            "0",
            "--json",
        ])
        .output()
        .expect("perf-gate fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));

    let _ = fs::remove_dir_all(&dir);
}
