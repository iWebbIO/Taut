use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_sarif_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn sarif_emits_clean_report_for_examples_and_flags_violations() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let dir = temp_dir("e2e");

    // 1. Clean multi-skill bundle produces 0 findings and valid SARIF 2.1.0 file.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let clean_bundle = dir.join("workspace-ops.taut");
    let clean_sarif = dir.join("clean.sarif");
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
            "1.4.0",
            "-o",
            clean_bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile examples")
        .success());

    let out = Command::new(bin)
        .args([
            "sarif",
            clean_bundle.to_str().unwrap(),
            "-o",
            clean_sarif.to_str().unwrap(),
            "--strict",
        ])
        .output()
        .expect("run taut sarif on clean bundle");
    assert!(
        out.status.success(),
        "clean bundle should pass strict sarif: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sarif_text = fs::read_to_string(&clean_sarif).expect("read sarif file");
    assert!(sarif_text.contains("\"version\":\"2.1.0\""));
    assert!(sarif_text.contains("\"results\":[]"));
    assert!(sarif_text.contains("\"error_count\":0"));

    // 2. Bundle with uninitialized register read + irreversible tool retries triggers TAUT004 & TAUT006.
    let bad_manifest = dir.join("bad.taut.toml");
    let bad_bundle = dir.join("bad.taut");
    let bad_sarif = dir.join("bad.sarif");
    fs::write(
        &bad_manifest,
        r#"
[skill]
name = "risky_ops"
version = "1.0.0"
entry_node = "danger"

[[triggers]]
phrase = "execute risky external purge operation"
target_node = "danger"
min_confidence = 0.50
priority = 10

[[shards]]
id = "s1"
tokens = 36
prompt = "Execute the external purge action carefully with verified identifiers."

[[tools]]
name = "purge_account"
side_effect = "external_irreversible"
schema = '{"type":"object","properties":{"account_id":{"type":"string"}},"required":["account_id"]}'

[[nodes]]
id = "danger"
shard = "s1"
tools = ["purge_account"]
register_reads = ["uninit_reg"]
escape_action = "escalate_to_llm"
max_retries = 2
min_confidence = 0.70

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
    )
    .expect("write bad manifest");

    assert!(Command::new(bin)
        .args([
            "compile",
            bad_manifest.to_str().unwrap(),
            "-o",
            bad_bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile bad manifest")
        .success());

    let bad_out = Command::new(bin)
        .args([
            "sarif",
            bad_bundle.to_str().unwrap(),
            "-o",
            bad_sarif.to_str().unwrap(),
            "--strict",
        ])
        .output()
        .expect("run taut sarif on bad bundle");
    assert!(!bad_out.status.success(), "bad bundle must fail sarif gate");
    let bad_text = fs::read_to_string(&bad_sarif).expect("read bad sarif file");
    assert!(bad_text.contains("\"ruleId\":\"TAUT004\""));
    assert!(bad_text.contains("\"ruleId\":\"TAUT006\""));
    assert!(bad_text.contains("partialFingerprints"));

    let _ = fs::remove_dir_all(&dir);
}
