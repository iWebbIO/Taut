#![forbid(unsafe_code)]
#![deny(warnings)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_cli_test_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

const OPS_MANIFEST: &str = r#"
[skill]
name = "ops_triage"
version = "0.1.0"
entry_node = "check_health"

[[triggers]]
phrase = "inspect production kubernetes deployment health and check cluster rollout status"
target_node = "check_health"
min_confidence = 0.55
priority = 10

[[shards]]
id = "health_shard"
tokens = 36
prompt = "Inspect production kubernetes deployment health using the scoped status tool and extract release_id and health registers concisely."

[[tools]]
name = "fetch_health"
side_effect = "read_only"
schema = '{"type":"object","properties":{"cluster":{"type":"string"}}}'

[[nodes]]
id = "check_health"
shard = "health_shard"
tools = ["fetch_health"]
register_writes = ["release_id", "health"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;

const BILLING_MANIFEST: &str = r#"
[skill]
name = "billing_refund"
version = "0.1.0"
entry_node = "issue_refund"

[[triggers]]
phrase = "refund customer invoice payment and reverse duplicate stripe billing charge"
target_node = "issue_refund"
min_confidence = 0.55
priority = 10

[[shards]]
id = "refund_shard"
tokens = 38
prompt = "Process an approved customer invoice refund using the scoped refund tool and record refund_id and status registers concisely."

[[tools]]
name = "refund_invoice"
side_effect = "external_irreversible"
schema = '{"type":"object","properties":{"invoice_id":{"type":"string"}}}'

[[nodes]]
id = "issue_refund"
shard = "refund_shard"
tools = ["refund_invoice"]
register_writes = ["refund_id", "status"]
max_retries = 0
min_confidence = 0.70
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;

const COLLIDING_OPS_MANIFEST: &str = r#"
[skill]
name = "ops_duplicate"
version = "0.1.0"
entry_node = "check_health_v2"

[[triggers]]
phrase = "inspect production kubernetes deployment health and check cluster rollout status"
target_node = "check_health_v2"
min_confidence = 0.55
priority = 10

[[shards]]
id = "health_shard_v2"
tokens = 36
prompt = "Inspect production kubernetes deployment health using the scoped v2 status tool and extract release_id concisely."

[[tools]]
name = "fetch_health_v2"
side_effect = "read_only"
schema = '{"type":"object","properties":{"cluster":{"type":"string"}}}'

[[nodes]]
id = "check_health_v2"
shard = "health_shard_v2"
tools = ["fetch_health_v2"]
register_writes = ["release_id"]
max_retries = 0
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;

#[test]
fn cli_compile_inspect_and_merge_end_to_end() {
    let dir = temp_dir("e2e");
    let ops_toml = dir.join("ops.taut.toml");
    let billing_toml = dir.join("billing.taut.toml");
    let ops_bundle = dir.join("ops.taut");
    let billing_bundle = dir.join("billing.taut");
    let merged_bundle = dir.join("merged.taut");

    fs::write(&ops_toml, OPS_MANIFEST).expect("write ops manifest");
    fs::write(&billing_toml, BILLING_MANIFEST).expect("write billing manifest");

    // 1. Compile ops bundle
    let out1 = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            ops_toml.to_str().unwrap(),
            "-o",
            ops_bundle.to_str().unwrap(),
            "--name",
            "ops-pack",
        ])
        .output()
        .expect("run taut compile ops");
    assert!(
        out1.status.success(),
        "compile ops failed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let stdout1 = String::from_utf8(out1.stdout).expect("utf8");
    assert!(stdout1.contains("bundle: ops-pack v0.1.0"));
    assert!(stdout1.contains("0 idle tokens, 0 routing tokens"));

    // 2. Compile billing bundle
    let out2 = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            billing_toml.to_str().unwrap(),
            "-o",
            billing_bundle.to_str().unwrap(),
            "--name",
            "billing-pack",
        ])
        .output()
        .expect("run taut compile billing");
    assert!(
        out2.status.success(),
        "compile billing failed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );

    // 3. Merge the two compiled .taut bundles
    let merge_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "merge",
            ops_bundle.to_str().unwrap(),
            billing_bundle.to_str().unwrap(),
            "-o",
            merged_bundle.to_str().unwrap(),
            "--name",
            "combined-ops-billing",
            "--version",
            "1.2.0",
        ])
        .output()
        .expect("run taut merge");
    assert!(
        merge_out.status.success(),
        "merge failed: {}",
        String::from_utf8_lossy(&merge_out.stderr)
    );
    let merge_stdout = String::from_utf8(merge_out.stdout).expect("utf8");
    assert!(merge_stdout.contains("Merged 2 bundles"));
    assert!(merge_stdout.contains("ops_triage, billing_refund"));
    assert!(merge_stdout.contains("collisions: 0"));

    // 4. Inspect the merged bundle
    let inspect_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["inspect", merged_bundle.to_str().unwrap()])
        .output()
        .expect("run taut inspect");
    assert!(
        inspect_out.status.success(),
        "inspect failed: {}",
        String::from_utf8_lossy(&inspect_out.stderr)
    );
    let inspect_stdout = String::from_utf8(inspect_out.stdout).expect("utf8");
    assert!(inspect_stdout.contains("Integrity: VERIFIED"));
    assert!(inspect_stdout.contains("combined-ops-billing v1.2.0"));
    assert!(inspect_stdout.contains("0 idle context tokens"));
    assert!(inspect_stdout.contains("SHARDS (2 total"));
    assert!(inspect_stdout.contains("TOOLS (2 total, max 1/node"));
    assert!(inspect_stdout.contains("PASS (0 collisions)"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_merge_rejects_colliding_bundles_and_inspect_rejects_corrupted_bundle() {
    let dir = temp_dir("errors");
    let ops_toml = dir.join("ops.taut.toml");
    let dup_toml = dir.join("dup.taut.toml");
    let ops_bundle = dir.join("ops.taut");
    let dup_bundle = dir.join("dup.taut");
    let merged_bundle = dir.join("merged.taut");

    fs::write(&ops_toml, OPS_MANIFEST).expect("write ops");
    fs::write(&dup_toml, COLLIDING_OPS_MANIFEST).expect("write dup");

    for (src, dst) in [(&ops_toml, &ops_bundle), (&dup_toml, &dup_bundle)] {
        let res = Command::new(env!("CARGO_BIN_EXE_taut"))
            .args([
                "compile",
                src.to_str().unwrap(),
                "-o",
                dst.to_str().unwrap(),
            ])
            .output()
            .expect("compile");
        assert!(
            res.status.success(),
            "compile failed: {}",
            String::from_utf8_lossy(&res.stderr)
        );
    }

    // Merging two bundles with identical routing triggers must fail with a collision diagnostic.
    let merge_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "merge",
            ops_bundle.to_str().unwrap(),
            dup_bundle.to_str().unwrap(),
            "-o",
            merged_bundle.to_str().unwrap(),
        ])
        .output()
        .expect("run taut merge collision");
    assert!(!merge_fail.status.success());
    let stderr = String::from_utf8(merge_fail.stderr).expect("utf8");
    assert!(stderr.contains("trigger vector collision detected"));

    // Flip a byte in ops.taut and verify `taut inspect` rejects the corrupted CRC32 bundle.
    let mut corrupted = fs::read(&ops_bundle).expect("read ops.taut");
    let last = corrupted.len() - 1;
    corrupted[last] ^= 0xFF;
    let corrupt_path = dir.join("corrupted.taut");
    fs::write(&corrupt_path, corrupted).expect("write corrupted");

    let inspect_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["inspect", corrupt_path.to_str().unwrap()])
        .output()
        .expect("run taut inspect corrupted");
    assert!(!inspect_fail.status.success());
    let inspect_stderr = String::from_utf8(inspect_fail.stderr).expect("utf8");
    assert!(inspect_stderr.contains("invalid bundle"));

    let _ = fs::remove_dir_all(&dir);
}
