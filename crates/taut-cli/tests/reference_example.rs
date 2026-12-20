#![forbid(unsafe_code)]
#![deny(warnings)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use taut_format::TautBundle;
use taut_router::{QuantizedRouter, RouteDecision};
use taut_runtime::idle_context_overhead;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_ref_ex_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn reference_multi_skill_example_compiles_deterministically_routes_at_zero_tokens_and_runs_end_to_end(
) {
    assert_eq!(idle_context_overhead(), 0);

    let root = workspace_root();
    let example_dir = root.join("examples").join("multi-skill");
    let incident = example_dir.join("incident_triage.taut.toml");
    let billing = example_dir.join("billing_refund.taut.toml");
    let release = example_dir.join("git_release.taut.toml");

    assert!(incident.is_file(), "missing incident_triage.taut.toml");
    assert!(billing.is_file(), "missing billing_refund.taut.toml");
    assert!(release.is_file(), "missing git_release.taut.toml");

    let tmp = temp_dir("multi_skill");
    let bundle_a = tmp.join("workspace-ops-a.taut");
    let bundle_b = tmp.join("workspace-ops-b.taut");

    // 1. Compile twice and verify byte-for-byte determinism.
    for out_path in [&bundle_a, &bundle_b] {
        let out = Command::new(env!("CARGO_BIN_EXE_taut"))
            .args([
                "compile",
                incident.to_str().unwrap(),
                billing.to_str().unwrap(),
                release.to_str().unwrap(),
                "-o",
                out_path.to_str().unwrap(),
                "--name",
                "workspace-ops",
                "--version",
                "0.1.0",
            ])
            .output()
            .expect("run taut compile");
        assert!(
            out.status.success(),
            "compile failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let bytes_a = fs::read(&bundle_a).expect("read bundle_a");
    let bytes_b = fs::read(&bundle_b).expect("read bundle_b");
    assert_eq!(
        bytes_a, bytes_b,
        "reference compilation must be byte-deterministic"
    );

    // 2. Inspect compiled bundle and verify zero idle overhead & 0 collisions.
    let inspect = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["inspect", bundle_a.to_str().unwrap()])
        .output()
        .expect("run taut inspect");
    assert!(
        inspect.status.success(),
        "inspect failed: {}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let inspect_stdout = String::from_utf8(inspect.stdout).expect("utf8");
    assert!(inspect_stdout.contains("Integrity: VERIFIED"));
    assert!(inspect_stdout.contains("Skills (3): incident_triage, billing_refund, git_release"));
    assert!(inspect_stdout.contains("0 idle context tokens | 0 local routing LLM tokens"));
    assert!(inspect_stdout.contains("SHARDS (6 total"));
    assert!(inspect_stdout.contains("TOOLS (5 total, max 1/node"));
    assert!(inspect_stdout.contains("PASS (0 collisions)"));

    // 3. Verify all three skills route to distinct entry nodes at 0 LLM tokens.
    let decoded = TautBundle::decode(&bytes_a).expect("decode compiled reference bundle");
    let router = QuantizedRouter::from_bundle(&decoded).expect("router");
    let skill_queries = [
        "investigate production database outage and check cluster error logs",
        "refund customer billing invoice and reverse duplicate stripe charge",
        "verify continuous integration build status and publish release tag",
    ];
    let mut matched_nodes = BTreeSet::new();
    for query in skill_queries {
        let trace = router
            .route_hierarchical_with_trace(query, 3)
            .expect("route query");
        assert_eq!(trace.llm_tokens_used, 0);
        match trace.final_decision {
            RouteDecision::Matched { target_node_id, .. } => {
                matched_nodes.insert(target_node_id);
            }
            RouteDecision::EscapeHatch { reason } => {
                panic!("expected in-domain match for '{query}', got escape {reason:?}");
            }
        }
    }
    assert_eq!(
        matched_nodes.len(),
        3,
        "each reference skill must route to a distinct entry node"
    );

    // 4. Execute each skill through `taut run --trace` and verify deterministic completion, pruning, and savings.
    for query in skill_queries {
        let run = Command::new(env!("CARGO_BIN_EXE_taut"))
            .args([
                "run",
                bundle_a.to_str().unwrap(),
                "--query",
                query,
                "--trace",
            ])
            .output()
            .expect("run taut run");
        assert!(
            run.status.success(),
            "run failed for '{query}': {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let stdout = String::from_utf8(run.stdout).expect("utf8");
        assert!(stdout.contains("Status: COMPLETED"));
        assert!(stdout.contains("0 local routing LLM tokens, 0 idle tokens"));
        assert!(stdout.contains("100.0% idle reduction"));
        assert!(stdout.contains(r#""idle_context_tokens":0"#));
        assert!(stdout.contains(r#""routing_llm_tokens":0"#));
    }

    // 5. Out-of-domain query escalates cleanly via escape hatch.
    let escape_run = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "run",
            bundle_a.to_str().unwrap(),
            "--query",
            "write a haiku about autumn maple leaves in kyoto",
        ])
        .output()
        .expect("run out-of-domain query");
    assert!(escape_run.status.success());
    let escape_stdout = String::from_utf8(escape_run.stdout).expect("utf8");
    assert!(escape_stdout.contains("Status: ESCALATED"));

    let _ = fs::remove_dir_all(&tmp);
}
