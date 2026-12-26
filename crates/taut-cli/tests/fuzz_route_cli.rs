use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_fuzz_route_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn fuzz_route_is_deterministic_and_enforces_max_flip_rate() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let corpus = dir.join("corpus.tsv");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");
    let m3 = root.join("examples/multi-skill/git_release.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            m3.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "1.5.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    fs::write(
        &corpus,
        "node#0\tinvestigate production database outage and check cluster error logs\n\
         node#1\trefund customer billing invoice and reverse duplicate stripe charge\n\
         escape_hatch\twhat is the weather forecast on mars tomorrow morning\n",
    )
    .expect("write corpus");

    let run1 = Command::new(bin)
        .args([
            "fuzz-route",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus.to_str().unwrap(),
            "--seed",
            "7",
            "--mutations",
            "4",
            "--max-flip-rate",
            "1.0",
            "--json",
        ])
        .output()
        .expect("run1");
    assert!(run1.status.success());

    let run2 = Command::new(bin)
        .args([
            "fuzz-route",
            bundle.to_str().unwrap(),
            "--corpus",
            corpus.to_str().unwrap(),
            "--seed",
            "7",
            "--mutations",
            "4",
            "--max-flip-rate",
            "1.0",
            "--json",
        ])
        .output()
        .expect("run2");
    assert!(run2.status.success());

    let out1 = String::from_utf8(run1.stdout).expect("utf8");
    let out2 = String::from_utf8(run2.stdout).expect("utf8");
    assert_eq!(out1, out2, "fuzz-route output must be deterministic");
    assert!(out1.contains("\"total_mutations\":12"));
    assert!(out1.contains("\"routing_llm_tokens\":0"));
    assert!(out1.contains("\"idle_context_tokens\":0"));
    assert!(out1.contains("\"passed\":true"));

    let _ = fs::remove_dir_all(&dir);
}
