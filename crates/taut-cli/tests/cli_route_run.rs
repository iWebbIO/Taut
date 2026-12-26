#![forbid(unsafe_code)]
#![deny(warnings)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_cli_m52_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

const INCIDENT_MANIFEST: &str = r#"
[skill]
name = "incident_ops"
version = "0.1.0"
entry_node = "fetch_status"

[[triggers]]
phrase = "inspect production database outage and check incident status"
target_node = "fetch_status"
min_confidence = 0.50
priority = 10

[[shards]]
id = "fetch_shard"
tokens = 36
prompt = "Fetch active production database incident telemetry using the scoped status tool and extract ticket_id and status registers."

[[shards]]
id = "summary_shard"
tokens = 34
prompt = "Summarize the verified incident ticket status using declared ticket_id and status registers without raw diagnostic dumps."

[[tools]]
name = "fetch_db_status"
side_effect = "read_only"
schema = '{"type":"object","properties":{"cluster":{"type":"string"}}}'

[[nodes]]
id = "fetch_status"
shard = "fetch_shard"
tools = ["fetch_db_status"]
register_writes = ["ticket_id", "status"]
max_retries = 1
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:summarize"

[[nodes]]
id = "summarize"
shard = "summary_shard"
tools = []
register_reads = ["ticket_id", "status"]
max_retries = 0
min_confidence = 0.65
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;

#[test]
fn cli_route_and_run_report_zero_tokens_pruning_and_legacy_savings() {
    let dir = temp_dir("route_run");
    let manifest_path = dir.join("incident.taut.toml");
    let bundle_path = dir.join("incident.taut");
    fs::write(&manifest_path, INCIDENT_MANIFEST).expect("write manifest");

    let compile_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            manifest_path.to_str().unwrap(),
            "-o",
            bundle_path.to_str().unwrap(),
            "--name",
            "incident-bundle",
        ])
        .output()
        .expect("compile");
    assert!(
        compile_out.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile_out.stderr)
    );

    // 1. `taut route` matches in-domain query at 0 LLM tokens.
    let route_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "route",
            bundle_path.to_str().unwrap(),
            "--query",
            "inspect production database outage and check incident status",
        ])
        .output()
        .expect("run taut route");
    assert!(
        route_out.status.success(),
        "route failed: {}",
        String::from_utf8_lossy(&route_out.stderr)
    );
    let route_stdout = String::from_utf8(route_out.stdout).expect("utf8");
    assert!(route_stdout.contains("Idle context: 0 tokens | Routing LLM tokens: 0"));
    assert!(route_stdout.contains("Decision: MATCHED node #"));
    assert!(route_stdout.contains("ROUTING HOPS"));

    // 2. `taut run --trace` executes 2-step deterministic graph, prunes raw output, and prints legacy comparison + NDJSON trace.
    let run_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "run",
            bundle_path.to_str().unwrap(),
            "--query",
            "inspect production database outage and check incident status",
            "--trace",
        ])
        .output()
        .expect("run taut run");
    assert!(
        run_out.status.success(),
        "run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_stdout = String::from_utf8(run_out.stdout).expect("utf8");
    assert!(run_stdout.contains("Status: COMPLETED"));
    assert!(run_stdout.contains("0 local routing LLM tokens, 0 idle tokens"));
    assert!(run_stdout.contains("Dynamic pruning: 1 event(s)"));
    assert!(run_stdout.contains("LEGACY SKILL.MD / MCP COMPARISON"));
    assert!(run_stdout.contains("100.0% idle reduction"));
    assert!(run_stdout.contains("TRACE (NDJSON)"));
    assert!(run_stdout.contains(r#""event":"budget_summary""#));

    // 3. Out-of-domain query triggers escape hatch cleanly in both `route` and `run`.
    let route_esc = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "route",
            bundle_path.to_str().unwrap(),
            "--query",
            "bake chocolate croissants with almond paste",
        ])
        .output()
        .expect("run taut route escape");
    assert!(route_esc.status.success());
    let route_esc_stdout = String::from_utf8(route_esc.stdout).expect("utf8");
    assert!(route_esc_stdout.contains("Decision: ESCAPE_HATCH"));

    let run_esc = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "run",
            bundle_path.to_str().unwrap(),
            "--query",
            "bake chocolate croissants with almond paste",
        ])
        .output()
        .expect("run taut run escape");
    assert!(run_esc.status.success());
    let run_esc_stdout = String::from_utf8(run_esc.stdout).expect("utf8");
    assert!(run_esc_stdout.contains("Status: ESCALATED"));

    let _ = fs::remove_dir_all(&dir);
}
