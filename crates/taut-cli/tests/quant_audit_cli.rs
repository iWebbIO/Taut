use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_quant_audit_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn quant_audit_sweeps_dimensions_and_reports_snr_and_drift() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let corpus = dir.join("corpus.tsv");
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
            "1.6.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    fs::write(
        &corpus,
        "node#0\tinvestigate production database outage and check cluster error logs\n\
         node#1\trefund customer billing invoice and reverse duplicate stripe charge\n",
    )
    .expect("write corpus");

    let out = Command::new(bin)
        .args([
            "quant-audit",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus.to_str().unwrap(),
            "--dims",
            "64,128,256",
            "--max-drift",
            "0.25",
            "--json",
        ])
        .output()
        .expect("run quant-audit");
    assert!(out.status.success(), "quant-audit should pass");
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    assert!(stdout.contains("\"bundle_dim\":128"));
    assert!(stdout.contains("\"dim\":64"));
    assert!(stdout.contains("\"dim\":128,\"is_bundle_dim\":true"));
    assert!(stdout.contains("\"dim\":256"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));
    assert!(stdout.contains("\"routing_llm_tokens\":0"));
    assert!(stdout.contains("\"passed\":true"));

    let _ = fs::remove_dir_all(&dir);
}
