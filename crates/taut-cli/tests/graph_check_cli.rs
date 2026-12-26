use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("taut_graph_check_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn compile_manifests(manifests: &[&Path], out_path: &Path, name: &str) {
    let mut args = vec!["compile"];
    let path_strs: Vec<&str> = manifests
        .iter()
        .map(|p| p.to_str().expect("utf8 path"))
        .collect();
    args.extend(path_strs);
    args.extend([
        "-o",
        out_path.to_str().expect("utf8 path"),
        "--name",
        name,
        "--version",
        "1.2.0",
    ]);
    let status = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(&args)
        .status()
        .expect("run taut compile");
    assert!(status.success(), "taut compile must succeed for {name}");
}

#[test]
fn graph_check_passes_multi_skill_example_and_enforces_max_depth() {
    let dir = temp_dir("example");
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let examples = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("examples/multi-skill");

    let inc = examples.join("incident_triage.taut.toml");
    let bil = examples.join("billing_refund.taut.toml");
    let rel = examples.join("git_release.taut.toml");

    let bundle_path = dir.join("multi.taut");
    compile_manifests(&[&inc, &bil, &rel], &bundle_path, "workspace-ops");

    // 1. Clean pass in JSON mode
    let ok = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "graph-check",
            bundle_path.to_str().expect("utf8"),
            "--forbid-cycles",
            "--strict",
            "--max-depth",
            "2",
            "--json",
        ])
        .output()
        .expect("run graph-check");
    assert!(
        ok.status.success(),
        "example bundle should pass graph-check: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\": true"));
    assert!(stdout.contains("\"max_execution_depth\": 2"));
    assert!(stdout.contains("\"unreachable_nodes\": []"));
    assert!(stdout.contains("\"cycles\": []"));

    // 2. --max-depth 1 fails on 2-node skills
    let fail_depth = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "graph-check",
            bundle_path.to_str().expect("utf8"),
            "--max-depth",
            "1",
        ])
        .output()
        .expect("run graph-check max-depth 1");
    assert!(!fail_depth.status.success());
    let stderr = String::from_utf8(fail_depth.stderr).expect("utf8");
    assert!(stderr.contains("Graph Check: FAIL"));
    assert!(stderr.contains("exceeds --max-depth 1"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn graph_check_detects_uninitialized_register_read() {
    let dir = temp_dir("uninit_reg");
    let manifest_path = dir.join("bad_reg.taut.toml");

    fs::write(
        &manifest_path,
        r#"[skill]
name = "uninit_demo"
version = "1.0.0"
entry_node = "step_one"

[[triggers]]
phrase = "inspect cluster health and verify metrics"
target_node = "step_one"
min_confidence = 0.55
priority = 10

[[shards]]
id = "s1"
tokens = 34
prompt = "Read the missing_reg register and report cluster health concisely without storing raw tool payloads."

[[nodes]]
id = "step_one"
shard = "s1"
tools = []
register_reads = ["missing_reg"]
max_retries = 0
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
    )
    .expect("write manifest");

    let bundle_path = dir.join("bad_reg.taut");
    compile_manifests(&[&manifest_path], &bundle_path, "uninit");

    let out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["graph-check", bundle_path.to_str().expect("utf8"), "--json"])
        .output()
        .expect("run graph-check on uninit register");
    assert!(
        !out.status.success(),
        "uninitialized register read must fail graph-check"
    );
    let stderr = String::from_utf8(out.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\": false"));
    assert!(stderr.contains("\"register\": \"missing_reg\""));

    let _ = fs::remove_dir_all(&dir);
}
