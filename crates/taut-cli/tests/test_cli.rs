use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("taut_test_cli_{}_{}", name, std::process::id()));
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
            "1.2.0",
        ])
        .status()
        .expect("run taut compile");
    assert!(status.success(), "taut compile must succeed");
}

#[test]
fn test_runner_passes_declarative_node_register_and_tool_assertions() {
    let dir = temp_dir("pass");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    let suite_path = dir.join("smoke.jsonl");
    let suite = "\
# Declarative smoke-test suite
{\"name\":\"incident-triage\",\"query\":\"investigate production database outage and check cluster error logs\",\"expect_status\":\"completed\",\"expect_node\":5,\"expect_final_node\":6,\"expect_path\":[5,6],\"expect_registers\":[\"ticket_id\",\"severity\"],\"expect_tool\":\"incident_triage::fetch_cluster_logs\",\"forbid_tools\":[\"billing_refund::submit_refund\"],\"max_steps\":2}
{\"name\":\"billing-refund\",\"query\":\"refund customer billing invoice and reverse duplicate stripe charge\",\"expect_status\":\"completed\",\"expect_node\":2,\"expect_final_node\":1,\"expect_path\":[2,1],\"expect_registers\":[\"invoice_id\",\"eligible\",\"refund_id\"],\"expect_tools\":[\"billing_refund::lookup_invoice\",\"billing_refund::submit_refund\"]}
{\"name\":\"out-of-domain\",\"query\":\"what is the weather forecast on mars tomorrow morning\",\"expect_status\":\"escalated\",\"forbid_tools\":[\"incident_triage::fetch_cluster_logs\",\"billing_refund::submit_refund\"]}
";
    fs::write(&suite_path, suite).expect("write suite");

    // 1. Human-readable run
    let human = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "test",
            bundle_path.to_str().expect("utf8"),
            "--suite",
            suite_path.to_str().expect("utf8"),
        ])
        .output()
        .expect("run taut test");
    assert!(
        human.status.success(),
        "taut test must pass: stdout={}\nstderr={}",
        String::from_utf8_lossy(&human.stdout),
        String::from_utf8_lossy(&human.stderr)
    );
    let stdout = String::from_utf8(human.stdout).expect("utf8");
    assert!(stdout.contains("Taut Smoke-Test Suite [PASS]"));
    assert!(stdout.contains("Cases: 3/3 passed, 0 failed, 0 skipped"));
    assert!(stdout.contains("idle_context_tokens=0, routing_llm_tokens=0"));

    // 2. JSON run
    let json_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "test",
            bundle_path.to_str().expect("utf8"),
            "--suite",
            suite_path.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run taut test --json");
    assert!(json_out.status.success(), "taut test --json must pass");
    let json_text = String::from_utf8(json_out.stdout).expect("utf8");
    assert!(json_text.contains("\"passed_all\":true"));
    assert!(json_text.contains("\"passed_cases\":3"));
    assert!(json_text.contains("\"failed_cases\":0"));
    assert!(json_text.contains("\"idle_context_tokens\":0"));
    assert!(json_text.contains("\"total_routing_llm_tokens\":0"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_runner_enforces_deny_side_effect_and_fails_on_assertion_mismatch() {
    let dir = temp_dir("policy_and_fail");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    // Policy-aware smoke test expecting submit_refund to be blocked under --deny-side-effect external_irreversible
    let policy_suite = dir.join("policy.jsonl");
    fs::write(
        &policy_suite,
        "{\"name\":\"refund-blocked\",\"query\":\"refund customer billing invoice and reverse duplicate stripe charge\",\"expect_status\":\"policy_blocked\",\"expect_tool\":\"billing_refund::lookup_invoice\",\"expect_blocked_tool\":\"billing_refund::submit_refund\",\"forbid_tools\":[\"billing_refund::submit_refund\"]}\n",
    )
    .expect("write policy suite");

    let policy_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "test",
            bundle_path.to_str().expect("utf8"),
            "--suite",
            policy_suite.to_str().expect("utf8"),
            "--deny-side-effect",
            "external_irreversible",
            "--json",
        ])
        .output()
        .expect("run taut test with policy");
    assert!(
        policy_out.status.success(),
        "policy smoke test must pass: stderr={}",
        String::from_utf8_lossy(&policy_out.stderr)
    );
    let policy_json = String::from_utf8(policy_out.stdout).expect("utf8");
    assert!(policy_json.contains("\"passed_all\":true"));
    assert!(policy_json.contains("\"blocked_tools\":[\"billing_refund::submit_refund\"]"));

    // Failing suite with --fail-fast stops after case 1 and returns non-zero exit code
    let fail_suite = dir.join("fail.jsonl");
    fs::write(
        &fail_suite,
        "{\"name\":\"wrong-node\",\"query\":\"investigate production database outage and check cluster error logs\",\"expect_node\":99,\"expect_tool\":\"nonexistent_tool\"}\n{\"name\":\"skipped-case\",\"query\":\"what is the weather forecast on mars tomorrow morning\",\"expect_status\":\"escalated\"}\n",
    )
    .expect("write fail suite");

    let fail_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "test",
            bundle_path.to_str().expect("utf8"),
            "--suite",
            fail_suite.to_str().expect("utf8"),
            "--fail-fast",
            "--json",
        ])
        .output()
        .expect("run failing taut test");
    assert!(
        !fail_out.status.success(),
        "mismatched assertion must return non-zero exit code"
    );
    let stderr = String::from_utf8(fail_out.stderr).expect("utf8");
    assert!(stderr.contains("\"passed_all\":false"));
    assert!(stderr.contains("\"failed_cases\":1"));
    assert!(stderr.contains("\"skipped_cases\":1"));
    assert!(stderr.contains("expected entry node #99"));
    assert!(stderr.contains("expected tool 'nonexistent_tool'"));

    let _ = fs::remove_dir_all(&dir);
}
