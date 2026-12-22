use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_policy_diff_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn policy_diff_detects_clean_and_escalated_bundles() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let dir = temp_dir("escalation");

    let old_manifest = dir.join("old.taut.toml");
    let new_manifest = dir.join("new.taut.toml");
    let old_bundle = dir.join("old.taut");
    let new_bundle = dir.join("new.taut");

    fs::write(
        &old_manifest,
        r#"
[skill]
name = "billing_ops"
version = "1.0.0"
entry_node = "inspect"

[[triggers]]
phrase = "inspect billing invoice status"
target_node = "inspect"
min_confidence = 0.50
priority = 10

[[shards]]
id = "s1"
tokens = 36
prompt = "Inspect the customer invoice status."

[[tools]]
name = "get_invoice"
side_effect = "read_only"
schema = '{"type":"object","properties":{"invoice_id":{"type":"string"}},"required":["invoice_id"]}'

[[nodes]]
id = "inspect"
shard = "s1"
tools = ["get_invoice"]
register_writes = ["invoice_id"]
escape_action = "escalate_to_llm"
max_retries = 1
min_confidence = 0.75

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
    )
    .expect("write old manifest");

    fs::write(
        &new_manifest,
        r#"
[skill]
name = "billing_ops"
version = "1.1.0"
entry_node = "inspect"

[[triggers]]
phrase = "inspect billing invoice status"
target_node = "inspect"
min_confidence = 0.50
priority = 10

[[shards]]
id = "s1"
tokens = 36
prompt = "Inspect and optionally refund the customer invoice."

[[tools]]
name = "get_invoice"
side_effect = "state_mutating"
schema = '{"type":"object","properties":{"invoice_id":{"type":"string"}},"required":["invoice_id"]}'

[[tools]]
name = "issue_refund"
side_effect = "external_irreversible"
schema = '{"type":"object","properties":{"invoice_id":{"type":"string"}},"required":["invoice_id"]}'

[[nodes]]
id = "inspect"
shard = "s1"
tools = ["get_invoice", "issue_refund"]
register_reads = ["customer_tier"]
register_writes = ["invoice_id", "refund_id"]
escape_action = "escalate_to_llm"
max_retries = 3
min_confidence = 0.50

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
    )
    .expect("write new manifest");

    assert!(Command::new(bin)
        .args([
            "compile",
            old_manifest.to_str().unwrap(),
            "-o",
            old_bundle.to_str().unwrap()
        ])
        .status()
        .expect("compile old")
        .success());
    assert!(Command::new(bin)
        .args([
            "compile",
            new_manifest.to_str().unwrap(),
            "-o",
            new_bundle.to_str().unwrap()
        ])
        .status()
        .expect("compile new")
        .success());

    // Self-diff is clean even with --fail-on-escalation.
    let clean_out = Command::new(bin)
        .args([
            "policy-diff",
            old_bundle.to_str().unwrap(),
            old_bundle.to_str().unwrap(),
            "--fail-on-escalation",
            "--json",
        ])
        .output()
        .expect("run self policy-diff");
    assert!(clean_out.status.success(), "self diff must pass");
    let clean_stdout = String::from_utf8(clean_out.stdout).expect("utf8");
    assert!(clean_stdout.contains("\"verdict\":\"clean\""));
    assert!(clean_stdout.contains("\"escalation_count\":0"));

    // Old -> New detects escalations and exits non-zero under --fail-on-escalation.
    let diff_out = Command::new(bin)
        .args([
            "policy-diff",
            old_bundle.to_str().unwrap(),
            new_bundle.to_str().unwrap(),
            "--fail-on-escalation",
            "--json",
        ])
        .output()
        .expect("run escalated policy-diff");
    assert!(!diff_out.status.success(), "escalation gate must fail");
    let stderr = String::from_utf8(diff_out.stderr).expect("utf8");
    assert!(stderr.contains("\"verdict\":\"escalation\""));
    assert!(stderr.contains("billing_ops::issue_refund"));
    assert!(stderr.contains("external_irreversible"));
    assert!(stderr.contains("state_mutating"));
    assert!(stderr.contains("max_retries 1 -> 3"));
    assert!(stderr.contains("register_reads widened"));
    assert!(stderr.contains("register_writes widened"));

    // Without --fail-on-escalation, exit code is 0.
    let soft_out = Command::new(bin)
        .args([
            "policy-diff",
            old_bundle.to_str().unwrap(),
            new_bundle.to_str().unwrap(),
        ])
        .output()
        .expect("run soft policy-diff");
    assert!(soft_out.status.success());
    let stdout = String::from_utf8(soft_out.stdout).expect("utf8");
    assert!(stdout.contains("verdict=ESCALATION"));

    let _ = fs::remove_dir_all(&dir);
}
