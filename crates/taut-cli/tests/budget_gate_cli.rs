use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("taut_budget_gate_{}_{}", name, std::process::id()));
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
        "1.1.0",
    ]);

    let status = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(&args)
        .status()
        .expect("run taut compile");
    assert!(status.success(), "taut compile must succeed for {name}");
}

#[test]
fn budget_gate_passes_identical_bundles_and_catches_byte_regression() {
    let dir = temp_dir("bytes");
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let examples = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("examples/multi-skill");

    let inc = examples.join("incident_triage.taut.toml");
    let bil = examples.join("billing_refund.taut.toml");

    let base_bundle = dir.join("base.taut");
    let larger_bundle = dir.join("larger.taut");
    compile_manifests(&[&inc], &base_bundle, "ops");
    compile_manifests(&[&inc, &bil], &larger_bundle, "ops");

    // 1. Identical baseline and candidate passes with 0 byte/token delta
    let ok = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "budget-gate",
            base_bundle.to_str().expect("utf8"),
            base_bundle.to_str().expect("utf8"),
            "--max-token-delta",
            "0",
            "--max-byte-delta",
            "0",
            "--max-p99-us",
            "50000",
            "--iterations",
            "20",
            "--json",
        ])
        .output()
        .expect("run budget-gate identical");
    assert!(
        ok.status.success(),
        "identical bundles should pass: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\": true"));
    assert!(stdout.contains("\"peak_token_delta\": 0"));
    assert!(stdout.contains("\"byte_delta\": 0"));
    assert!(stdout.contains("\"idle_context_tokens\": 0"));

    // 2. Larger candidate fails strict --max-byte-delta 0
    let fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "budget-gate",
            base_bundle.to_str().expect("utf8"),
            larger_bundle.to_str().expect("utf8"),
            "--max-byte-delta",
            "0",
            "--iterations",
            "20",
        ])
        .output()
        .expect("run budget-gate fail");
    assert!(
        !fail.status.success(),
        "larger bundle must fail --max-byte-delta 0"
    );
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("Budget Gate: FAIL"));
    assert!(stderr.contains("[FAIL] byte_delta"));

    // 3. Relaxed --max-byte-delta allows the larger bundle
    let relaxed = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "budget-gate",
            base_bundle.to_str().expect("utf8"),
            larger_bundle.to_str().expect("utf8"),
            "--max-byte-delta",
            "5000",
            "--iterations",
            "20",
        ])
        .output()
        .expect("run budget-gate relaxed");
    assert!(
        relaxed.status.success(),
        "relaxed byte budget should pass: {}",
        String::from_utf8_lossy(&relaxed.stderr)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn budget_gate_catches_peak_token_regression() {
    let dir = temp_dir("tokens");
    let m_small = dir.join("small.taut.toml");
    let m_bigger = dir.join("bigger.taut.toml");

    fs::write(
        &m_small,
        r#"[skill]
name = "budget_demo"
version = "1.0.0"
entry_node = "step"

[[triggers]]
phrase = "inspect cluster telemetry metrics and alert status"
target_node = "step"
min_confidence = 0.55
priority = 10

[[shards]]
id = "s1"
tokens = 32
prompt = "Inspect telemetry metrics using read_metrics and store status concisely in the register."

[[tools]]
name = "read_metrics"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "step"
shard = "s1"
tools = ["read_metrics"]
register_writes = ["status"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
    )
    .expect("write small manifest");

    fs::write(
        &m_bigger,
        r#"[skill]
name = "budget_demo"
version = "1.1.0"
entry_node = "step"

[[triggers]]
phrase = "inspect cluster telemetry metrics and alert status"
target_node = "step"
min_confidence = 0.55
priority = 10

[[shards]]
id = "s1"
tokens = 48
prompt = "Inspect telemetry metrics using read_metrics and store status concisely in the register with additional diagnostic context."

[[tools]]
name = "read_metrics"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "step"
shard = "s1"
tools = ["read_metrics"]
register_writes = ["status"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
    )
    .expect("write bigger manifest");

    let b1 = dir.join("small.taut");
    let b2 = dir.join("bigger.taut");
    compile_manifests(&[&m_small], &b1, "demo");
    compile_manifests(&[&m_bigger], &b2, "demo");

    // Default --max-token-delta 0 rejects +16 token jump
    let fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "budget-gate",
            b1.to_str().expect("utf8"),
            b2.to_str().expect("utf8"),
            "--iterations",
            "20",
            "--json",
        ])
        .output()
        .expect("run budget-gate token fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"peak_token_delta\": 16"));
    assert!(stderr.contains("\"name\": \"peak_token_delta\", \"passed\": false"));

    // Allowing +16 passes
    let pass = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "budget-gate",
            b1.to_str().expect("utf8"),
            b2.to_str().expect("utf8"),
            "--max-token-delta",
            "16",
            "--iterations",
            "20",
            "--json",
        ])
        .output()
        .expect("run budget-gate token pass");
    assert!(pass.status.success());

    let _ = fs::remove_dir_all(&dir);
}
