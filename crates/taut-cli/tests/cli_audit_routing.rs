#![forbid(unsafe_code)]
#![deny(warnings)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use taut_format::TautBundle;
use taut_router::{QuantizedRouter, RouteDecision};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("taut_cli_audit_routing_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_audit_routing_evaluates_tsv_and_jsonl_corpora_at_zero_llm_tokens() {
    let dir = temp_dir("corpus");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let incident = examples.join("incident_triage.taut.toml");
    let billing = examples.join("billing_refund.taut.toml");
    let bundle_path = dir.join("ops.taut");

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            incident.to_str().expect("incident"),
            billing.to_str().expect("billing"),
            "-o",
            bundle_path.to_str().expect("bundle"),
            "--name",
            "ops-audit",
            "--version",
            "0.4.0",
        ])
        .output()
        .expect("compile");
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    // Resolve compiled entry node IDs dynamically from the compiled bundle
    let raw = fs::read(&bundle_path).expect("read bundle");
    let bundle = TautBundle::decode(&raw).expect("decode bundle");
    let router = QuantizedRouter::from_bundle(&bundle).expect("router");

    let incident_node = match router
        .route_hierarchical_with_trace(
            "investigate production database outage and check cluster error logs",
            3,
        )
        .expect("route incident")
        .final_decision
    {
        RouteDecision::Matched { target_node_id, .. } => target_node_id,
        other => panic!("expected incident match, got {other:?}"),
    };
    let billing_node = match router
        .route_hierarchical_with_trace(
            "refund customer billing invoice and reverse duplicate stripe charge",
            3,
        )
        .expect("route billing")
        .final_decision
    {
        RouteDecision::Matched { target_node_id, .. } => target_node_id,
        other => panic!("expected billing match, got {other:?}"),
    };
    assert_ne!(incident_node, billing_node);

    // 1. Clean TSV corpus (2 matched + 1 expected escape hatch -> 100% accuracy)
    let tsv_path = dir.join("eval.tsv");
    let tsv_content = format!(
        "# Multi-skill routing evaluation corpus\n\
         expected\tquery\n\
         {incident_node}\tinvestigate production database outage and check cluster error logs\n\
         node#{billing_node}\trefund customer billing invoice and reverse duplicate stripe charge\n\
         escape_hatch\tzzzz qqqq xxxx unrelated gibberish tokens\n"
    );
    fs::write(&tsv_path, tsv_content).expect("write tsv");

    let tsv_pass = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "audit-routing",
            bundle_path.to_str().expect("bundle"),
            "--corpus",
            tsv_path.to_str().expect("tsv"),
            "--min-accuracy",
            "1.0",
            "--max-escape-rate",
            "0.5",
        ])
        .output()
        .expect("audit tsv");
    assert!(
        tsv_pass.status.success(),
        "audit-routing TSV failed: {}",
        String::from_utf8_lossy(&tsv_pass.stderr)
    );
    let tsv_out = String::from_utf8(tsv_pass.stdout).expect("utf8");
    assert!(tsv_out.contains("TAUT ROUTING AUDIT: PASS"));
    assert!(tsv_out.contains("Accuracy: 100.00% (3/3)"));
    assert!(tsv_out.contains("Routing LLM tokens: 0 | Idle context: 0 tokens"));
    assert!(tsv_out.contains("Confusion Pairs: none"));

    // 2. JSONL corpus with an intentional swap to verify confusion pairs & gate failure
    let jsonl_path = dir.join("eval.jsonl");
    let jsonl_content = format!(
        "{{\"expected\": {billing_node}, \"query\": \"investigate production database outage and check cluster error logs\"}}\n\
         {{\"expected\": {billing_node}, \"query\": \"refund customer billing invoice and reverse duplicate stripe charge\"}}\n\
         {{\"expected\": null, \"query\": \"zzzz qqqq xxxx unrelated gibberish tokens\"}}\n"
    );
    fs::write(&jsonl_path, jsonl_content).expect("write jsonl");

    let jsonl_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "audit-routing",
            bundle_path.to_str().expect("bundle"),
            "--corpus",
            jsonl_path.to_str().expect("jsonl"),
            "--min-accuracy",
            "0.90",
            "--max-escape-rate",
            "0.10",
            "--json",
        ])
        .output()
        .expect("audit jsonl");
    assert!(!jsonl_fail.status.success());
    let jf_err = String::from_utf8(jsonl_fail.stderr).expect("utf8");
    assert!(jf_err.contains(r#""passed":false"#));
    assert!(jf_err.contains(r#""total_queries":3"#));
    assert!(jf_err.contains(r#""correct":2"#));
    assert!(jf_err.contains(r#""incorrect":1"#));
    assert!(jf_err.contains(r#""routing_llm_tokens":0"#));
    assert!(jf_err.contains(r#""idle_context_tokens":0"#));
    let expected_pair = format!(
        r#"{{"expected":"node#{billing_node}","predicted":"node#{incident_node}","count":1}}"#
    );
    assert!(
        jf_err.contains(&expected_pair),
        "missing expected confusion pair {expected_pair} in {jf_err}"
    );
    assert!(jf_err.contains("--min-accuracy"));
    assert!(jf_err.contains("--max-escape-rate"));

    let _ = fs::remove_dir_all(&dir);
}
