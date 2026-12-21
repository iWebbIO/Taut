use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("taut_conflict_cli_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn compile_manifest(manifest_path: &Path, out_path: &Path, name: &str) {
    let status = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            manifest_path.to_str().expect("utf8 path"),
            "-o",
            out_path.to_str().expect("utf8 path"),
            "--name",
            name,
            "--version",
            "1.1.0",
        ])
        .status()
        .expect("run taut compile");
    assert!(status.success(), "taut compile must succeed for {name}");
}

#[test]
fn conflict_check_passes_on_disjoint_bundles_and_fails_on_duplicate_bundle() {
    let dir = temp_dir("disjoint_and_dup");
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let examples = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("examples/multi-skill");

    let b1 = dir.join("incident.taut");
    let b2 = dir.join("billing.taut");
    let b3 = dir.join("release.taut");

    compile_manifest(&examples.join("incident_triage.taut.toml"), &b1, "incident");
    compile_manifest(&examples.join("billing_refund.taut.toml"), &b2, "billing");
    compile_manifest(&examples.join("git_release.taut.toml"), &b3, "release");

    // Disjoint bundles pass in both text and JSON modes
    let pass_text = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "conflict-check",
            b1.to_str().expect("utf8"),
            b2.to_str().expect("utf8"),
            b3.to_str().expect("utf8"),
        ])
        .output()
        .expect("run conflict-check");
    assert!(
        pass_text.status.success(),
        "disjoint bundles should pass: {}",
        String::from_utf8_lossy(&pass_text.stderr)
    );
    let stdout = String::from_utf8(pass_text.stdout).expect("utf8");
    assert!(stdout.contains("Conflict Check: PASS"));
    assert!(stdout.contains("0 blocking conflict(s)"));

    let pass_json = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "conflict-check",
            b1.to_str().expect("utf8"),
            b2.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run conflict-check json");
    assert!(pass_json.status.success());
    let json_stdout = String::from_utf8(pass_json.stdout).expect("utf8");
    assert!(json_stdout.contains("\"passed\": true"));
    assert!(json_stdout.contains("\"blocking_conflicts\": 0"));

    // Comparing a bundle against itself detects routing, skill, and tool conflicts
    let fail_dup = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "conflict-check",
            b1.to_str().expect("utf8"),
            b1.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run conflict-check duplicate");
    assert!(!fail_dup.status.success(), "duplicate bundles must fail");
    let stderr = String::from_utf8(fail_dup.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\": false"));
    assert!(stderr.contains("\"routing_collisions\": ["));
    assert!(stderr.contains("\"skill_conflicts\": ["));
    assert!(stderr.contains("\"tool_conflicts\": ["));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn conflict_check_detects_side_effect_conflict_and_supports_allow_tool_overlap() {
    let dir = temp_dir("side_effect_conflict");
    let m1 = dir.join("alpha.taut.toml");
    let m2 = dir.join("beta.taut.toml");
    let m3 = dir.join("gamma.taut.toml");

    fs::write(
        &m1,
        r#"[skill]
name = "alpha_audit"
version = "1.0.0"
entry_node = "check"

[[triggers]]
phrase = "inspect kubernetes pod metrics and cluster telemetry logs"
target_node = "check"
min_confidence = 0.55
priority = 10

[[shards]]
id = "check_shard"
tokens = 34
prompt = "Read cluster telemetry metrics using the shared_ops tool and record a concise summary in the status register without performing mutations."

[[tools]]
name = "shared_ops"
side_effect = "read_only"
schema = '{"type":"object","properties":{"target":{"type":"string"}}}'

[[nodes]]
id = "check"
shard = "check_shard"
tools = ["shared_ops"]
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
    .expect("write alpha manifest");

    fs::write(
        &m2,
        r#"[skill]
name = "beta_purge"
version = "1.0.0"
entry_node = "purge"

[[triggers]]
phrase = "terminate stale billing invoices and reverse duplicate merchant charges"
target_node = "purge"
min_confidence = 0.55
priority = 10

[[shards]]
id = "purge_shard"
tokens = 35
prompt = "Execute an irreversible billing purge through the shared_ops tool and persist the confirmation identifier into the receipt register cleanly."

[[tools]]
name = "shared_ops"
side_effect = "external_irreversible"
schema = '{"type":"object","properties":{"target":{"type":"string"}}}'

[[nodes]]
id = "purge"
shard = "purge_shard"
tools = ["shared_ops"]
register_writes = ["receipt"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
    )
    .expect("write beta manifest");

    fs::write(
        &m3,
        r#"[skill]
name = "gamma_report"
version = "1.0.0"
entry_node = "report"

[[triggers]]
phrase = "compile quarterly revenue ledger and export accounting spreadsheet"
target_node = "report"
min_confidence = 0.55
priority = 10

[[shards]]
id = "report_shard"
tokens = 34
prompt = "Query quarterly accounting totals via shared_ops and write the concise summary into the ledger register without retaining raw payloads."

[[tools]]
name = "shared_ops"
side_effect = "read_only"
schema = '{"type":"object","properties":{"target":{"type":"string"}}}'

[[nodes]]
id = "report"
shard = "report_shard"
tools = ["shared_ops"]
register_writes = ["ledger"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
    )
    .expect("write gamma manifest");

    let b1 = dir.join("alpha.taut");
    let b2 = dir.join("beta.taut");
    let b3 = dir.join("gamma.taut");
    compile_manifest(&m1, &b1, "alpha");
    compile_manifest(&m2, &b2, "beta");
    compile_manifest(&m3, &b3, "gamma");

    // 1. Conflicting side-effect class must remain blocking even with --allow-tool-overlap
    let out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "conflict-check",
            b1.to_str().expect("utf8"),
            b2.to_str().expect("utf8"),
            "--allow-tool-overlap",
            "--json",
        ])
        .output()
        .expect("run conflict-check");
    assert!(
        !out.status.success(),
        "side-effect conflict must remain blocking even with --allow-tool-overlap"
    );
    let stderr = String::from_utf8(out.stderr).expect("utf8");
    assert!(stderr.contains("\"tool_name\": \"shared_ops\""));
    assert!(stderr.contains("\"side_effect_conflict\": true"));
    assert!(stderr.contains("\"blocking\": true"));

    // 2. Identical shared tool (read_only + identical schema) passes with --allow-tool-overlap
    let ok_shared = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "conflict-check",
            b1.to_str().expect("utf8"),
            b3.to_str().expect("utf8"),
            "--allow-tool-overlap",
            "--json",
        ])
        .output()
        .expect("run conflict-check with allowed shared tool");
    assert!(
        ok_shared.status.success(),
        "identical shared tool should pass with --allow-tool-overlap: {}",
        String::from_utf8_lossy(&ok_shared.stderr)
    );
    let ok_stdout = String::from_utf8(ok_shared.stdout).expect("utf8");
    assert!(ok_stdout.contains("\"passed\": true"));
    assert!(ok_stdout.contains("\"blocking\": false"));

    let _ = fs::remove_dir_all(&dir);
}
