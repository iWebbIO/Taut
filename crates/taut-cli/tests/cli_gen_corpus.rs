use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn taut_bin() -> &'static str {
    env!("CARGO_BIN_EXE_taut")
}

fn temp_file(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!("taut_cli_gen_corpus_{nanos}_{name}"))
}

#[test]
fn cli_gen_corpus_bootstraps_audit_routing_in_tsv_and_jsonl() {
    let bundle = temp_file("multi.taut");
    let tsv_corpus = temp_file("eval.tsv");
    let jsonl_corpus = temp_file("eval.jsonl");

    let compile_out = Command::new(taut_bin())
        .args([
            "compile",
            "../../examples/multi-skill/incident_triage.taut.toml",
            "../../examples/multi-skill/billing_refund.taut.toml",
            "../../examples/multi-skill/git_release.taut.toml",
            "-o",
            bundle.to_str().expect("utf8 path"),
            "--name",
            "workspace-ops",
            "--version",
            "0.9.0",
        ])
        .output()
        .expect("run taut compile");
    assert!(
        compile_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&compile_out.stderr)
    );

    // 1. Manifest-assisted TSV generation -> must achieve high accuracy in `taut audit-routing`
    let gen_tsv = Command::new(taut_bin())
        .args([
            "gen-corpus",
            bundle.to_str().expect("utf8 path"),
            "--manifest",
            "../../examples/multi-skill/incident_triage.taut.toml",
            "--manifest",
            "../../examples/multi-skill/billing_refund.taut.toml",
            "--manifest",
            "../../examples/multi-skill/git_release.taut.toml",
            "--variants",
            "2",
            "--negatives",
            "3",
            "-o",
            tsv_corpus.to_str().expect("utf8 path"),
            "--json",
        ])
        .output()
        .expect("run taut gen-corpus tsv");
    assert!(
        gen_tsv.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&gen_tsv.stderr)
    );
    let gen_tsv_json = String::from_utf8_lossy(&gen_tsv.stdout);
    assert!(gen_tsv_json.contains("\"ok\":true"));
    assert!(gen_tsv_json.contains("\"format\":\"tsv\""));
    assert!(gen_tsv_json.contains("\"routing_llm_tokens\":0"));

    let audit_tsv = Command::new(taut_bin())
        .args([
            "audit-routing",
            bundle.to_str().expect("utf8 path"),
            "--corpus",
            tsv_corpus.to_str().expect("utf8 path"),
            "--min-accuracy",
            "0.95",
            "--json",
        ])
        .output()
        .expect("run taut audit-routing on generated tsv");
    assert!(
        audit_tsv.status.success(),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&audit_tsv.stderr),
        String::from_utf8_lossy(&audit_tsv.stdout)
    );

    // 2. Bundle-only JSONL generation (no --manifest) -> parseable by `taut audit-routing`
    let gen_jsonl = Command::new(taut_bin())
        .args([
            "gen-corpus",
            bundle.to_str().expect("utf8 path"),
            "--variants",
            "2",
            "--negatives",
            "2",
            "-o",
            jsonl_corpus.to_str().expect("utf8 path"),
            "--json",
        ])
        .output()
        .expect("run taut gen-corpus jsonl");
    assert!(
        gen_jsonl.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&gen_jsonl.stderr)
    );
    let gen_jsonl_json = String::from_utf8_lossy(&gen_jsonl.stdout);
    assert!(gen_jsonl_json.contains("\"format\":\"jsonl\""));

    let audit_jsonl = Command::new(taut_bin())
        .args([
            "audit-routing",
            bundle.to_str().expect("utf8 path"),
            "--corpus",
            jsonl_corpus.to_str().expect("utf8 path"),
            "--json",
        ])
        .output()
        .expect("run taut audit-routing on generated jsonl");
    assert!(
        audit_jsonl.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&audit_jsonl.stderr)
    );

    // 3. Stdout determinism check
    let run1 = Command::new(taut_bin())
        .args(["gen-corpus", bundle.to_str().expect("utf8 path")])
        .output()
        .expect("stdout run 1");
    let run2 = Command::new(taut_bin())
        .args(["gen-corpus", bundle.to_str().expect("utf8 path")])
        .output()
        .expect("stdout run 2");
    assert!(run1.status.success() && run2.status.success());
    assert_eq!(run1.stdout, run2.stdout);

    let _ = fs::remove_file(&bundle);
    let _ = fs::remove_file(&tsv_corpus);
    let _ = fs::remove_file(&jsonl_corpus);
}
