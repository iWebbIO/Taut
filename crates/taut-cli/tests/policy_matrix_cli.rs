use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!(
        "taut_policy_matrix_{}_{}",
        name,
        std::process::id()
    ));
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
fn policy_matrix_emits_deterministic_markdown_csv_and_json() {
    let dir = temp_dir("formats");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    // 1. Markdown output
    let md_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "policy-matrix",
            bundle_path.to_str().expect("utf8"),
            "--format",
            "markdown",
        ])
        .output()
        .expect("run policy-matrix markdown");
    assert!(
        md_out.status.success(),
        "policy-matrix markdown failed: {}",
        String::from_utf8_lossy(&md_out.stderr)
    );
    let md = String::from_utf8(md_out.stdout).expect("utf8");
    assert!(md.contains("# Taut Security & Policy Matrix: workspace-ops v1.3.0"));
    assert!(md.contains("`billing_refund`"));
    assert!(md.contains("`incident_triage`"));
    assert!(md.contains("`external_irreversible`"));
    assert!(md.contains("`0 tokens`"));

    // 2. CSV written via -o
    let csv_path = dir.join("matrix.csv");
    let csv_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "policy-matrix",
            bundle_path.to_str().expect("utf8"),
            "--format",
            "csv",
            "-o",
            csv_path.to_str().expect("utf8"),
        ])
        .output()
        .expect("run policy-matrix csv");
    assert!(csv_out.status.success(), "policy-matrix csv must succeed");
    let csv = fs::read_to_string(&csv_path).expect("read csv");
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 7, "header + 6 nodes");
    assert!(lines[0].starts_with("skill,node_id,is_entry,shard_id,shard_tokens,tools"));

    // 3. JSON output
    let json_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "policy-matrix",
            bundle_path.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run policy-matrix json");
    assert!(json_out.status.success(), "policy-matrix json must succeed");
    let json = String::from_utf8(json_out.stdout).expect("utf8");
    assert!(json.contains("\"bundle_name\":\"workspace-ops\""));
    assert!(json.contains("\"total_nodes\":6"));
    assert!(json.contains("\"total_tools\":5"));
    assert!(json.contains("\"highest_side_effect\":\"external_irreversible\""));
    assert!(json.contains("\"idle_context_tokens\":0"));
    assert!(json.contains("\"routing_llm_tokens\":0"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn policy_matrix_rejects_unsupported_format() {
    let dir = temp_dir("bad_fmt");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    let out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "policy-matrix",
            bundle_path.to_str().expect("utf8"),
            "--format",
            "yaml",
        ])
        .output()
        .expect("run bad format");
    assert!(!out.status.success());
    let stderr = String::from_utf8(out.stderr).expect("utf8");
    assert!(stderr.contains("invalid --format 'yaml'"));

    let _ = fs::remove_dir_all(&dir);
}
