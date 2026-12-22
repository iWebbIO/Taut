use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("taut_tune_router_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn compile_example_bundle(out_path: &Path) {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let examples = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("examples/multi-skill");

    let status = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            examples
                .join("incident_triage.taut.toml")
                .to_str()
                .expect("utf8"),
            examples
                .join("billing_refund.taut.toml")
                .to_str()
                .expect("utf8"),
            examples
                .join("git_release.taut.toml")
                .to_str()
                .expect("utf8"),
            "-o",
            out_path.to_str().expect("utf8"),
            "--name",
            "workspace-ops",
            "--version",
            "1.3.0",
        ])
        .status()
        .expect("run taut compile");
    assert!(status.success(), "taut compile must succeed");
}

#[test]
fn tune_router_sweeps_grid_and_recommends_optimal_config() {
    let dir = temp_dir("sweep");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    let corpus_path = dir.join("eval.tsv");
    let corpus = "\
expected\tquery
node#5\tinvestigate production database outage and check cluster error logs
node#2\trefund customer billing invoice and reverse duplicate stripe charge
escape_hatch\twhat is the weather forecast on mars tomorrow morning
";
    fs::write(&corpus_path, corpus).expect("write corpus");

    let out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "tune-router",
            bundle_path.to_str().expect("utf8"),
            "--corpus",
            corpus_path.to_str().expect("utf8"),
            "--confidences",
            "0.40,0.50,0.60",
            "--margins",
            "0.00,0.05",
            "--min-accuracy",
            "0.95",
            "--max-escape-rate",
            "0.50",
            "--top",
            "3",
            "--json",
        ])
        .output()
        .expect("run taut tune-router");
    assert!(
        out.status.success(),
        "tune-router must succeed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = String::from_utf8(out.stdout).expect("utf8");
    assert!(json.contains("\"passed\":true"));
    assert!(json.contains("\"grid_size\":6"));
    assert!(json.contains("\"idle_context_tokens\":0"));
    assert!(json.contains("\"routing_llm_tokens\":0"));
    assert!(json.contains("\"total_queries\":3"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tune_router_fails_when_no_grid_point_meets_constraints() {
    let dir = temp_dir("unsat");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    let corpus_path = dir.join("eval.tsv");
    let corpus = "\
expected\tquery
node#5\tinvestigate production database outage and check cluster error logs
escape_hatch\twhat is the weather forecast on mars tomorrow morning
";
    fs::write(&corpus_path, corpus).expect("write corpus");

    // Require 100% accuracy AND <= 10% escape rate when 50% of corpus is escape_hatch (impossible)
    let out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "tune-router",
            bundle_path.to_str().expect("utf8"),
            "--corpus",
            corpus_path.to_str().expect("utf8"),
            "--confidences",
            "0.45,0.55",
            "--margins",
            "0.05",
            "--min-accuracy",
            "1.0",
            "--max-escape-rate",
            "0.10",
            "--json",
        ])
        .output()
        .expect("run unsatisfiable tune-router");
    assert!(
        !out.status.success(),
        "unsatisfiable constraints must return non-zero exit code"
    );
    let stderr = String::from_utf8(out.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));
    assert!(stderr.contains("\"qualifying_count\":0"));

    let _ = fs::remove_dir_all(&dir);
}
