#![forbid(unsafe_code)]
#![deny(warnings)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use taut_format::{
    BundleMetadata, EscapeAction, EscapePolicy, GraphNode, ShardRecord, ShardTable,
    SideEffectClass, StateGraph, TautBundle, ToolRecord, ToolRegistry, Transition,
    TransitionCondition, TransitionTarget, VectorEntry, VectorIndex,
};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("taut_cli_optimize_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_optimize_prunes_dead_code_reduces_size_and_passes_verify() {
    let dir = temp_dir("prune");
    let raw_path = dir.join("bloated.taut");
    let opt_path = dir.join("optimized.taut");

    let meta = BundleMetadata {
        bundle_name: "bloated-ops".to_string(),
        bundle_version: "0.5.0".to_string(),
        compiled_at_epoch_secs: 0,
        compiler_version: "0.1.0".to_string(),
        skill_names: vec!["ops".to_string()],
    };
    let shards = ShardTable::new(vec![
        ShardRecord::minimal_guard(1, 10, "Inspect active service alerts.").expect("s1"),
        ShardRecord::minimal_guard(2, 10, "Dead unreachable alert shard.").expect("s2"),
        ShardRecord::minimal_guard(3, 10, "Unused orphan shard.").expect("s3"),
    ])
    .expect("shards");
    let tools = ToolRegistry::new(vec![
        ToolRecord::new(
            1,
            "query_alerts",
            "{\"type\":\"object\"}",
            SideEffectClass::ReadOnly,
        )
        .expect("t1"),
        ToolRecord::new(
            2,
            "dead_tool",
            "{\"type\":\"object\"}",
            SideEffectClass::ReadOnly,
        )
        .expect("t2"),
    ])
    .expect("tools");
    let vec_vals = vec![100i8, 0, 0, 0];
    let vectors = VectorIndex::new(
        4,
        vec![
            VectorEntry::new(1, 0.01, 0.55, 5, vec_vals.clone()).expect("v1"),
            VectorEntry::new(1, 0.01, 0.50, 15, vec_vals).expect("v2"),
        ],
    )
    .expect("vectors");
    let graph = StateGraph::new(vec![
        GraphNode {
            node_id: 1,
            shard_id: 1,
            tool_ids: vec![1],
            register_reads: vec![],
            register_writes: vec!["alerts".to_string()],
            transitions: vec![Transition {
                priority: 10,
                condition: TransitionCondition::ToolSuccess,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(1, 0.5, EscapeAction::EscalateToLlm).expect("ep1"),
        },
        GraphNode {
            node_id: 42,
            shard_id: 2,
            tool_ids: vec![2],
            register_reads: vec![],
            register_writes: vec![],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(0, 0.5, EscapeAction::Abort).expect("ep42"),
        },
    ])
    .expect("graph");

    let bundle = TautBundle::new(meta, 1, shards, tools, vectors, graph).expect("bundle");
    let raw_bytes = bundle.encode().expect("encode");
    fs::write(&raw_path, &raw_bytes).expect("write bloated");

    // 1. Dry-run JSON reports exact removals without writing output file
    let dry = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "optimize",
            raw_path.to_str().expect("raw"),
            "--dry-run",
            "--json",
        ])
        .output()
        .expect("dry run");
    assert!(
        dry.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_out = String::from_utf8(dry.stdout).expect("utf8");
    assert!(dry_out.contains(r#""status":"dry_run""#));
    assert!(dry_out.contains(r#""nodes_removed":1"#));
    assert!(dry_out.contains(r#""shards_removed":2"#));
    assert!(dry_out.contains(r#""tools_removed":1"#));
    assert!(dry_out.contains(r#""vectors_removed":1"#));
    assert!(!opt_path.exists());

    // 2. Write optimized bundle and verify size shrink + CRC32 integrity via `taut verify`
    let opt = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "optimize",
            raw_path.to_str().expect("raw"),
            "-o",
            opt_path.to_str().expect("opt"),
        ])
        .output()
        .expect("optimize");
    assert!(
        opt.status.success(),
        "optimize failed: {}",
        String::from_utf8_lossy(&opt.stderr)
    );
    let opt_out = String::from_utf8(opt.stdout).expect("utf8");
    assert!(opt_out.contains("TAUT OPTIMIZE: WRITTEN"));

    let opt_bytes = fs::read(&opt_path).expect("read opt");
    assert!(opt_bytes.len() < raw_bytes.len());

    let verify = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["verify", opt_path.to_str().expect("opt"), "--json"])
        .output()
        .expect("verify");
    assert!(verify.status.success());
    let verify_out = String::from_utf8(verify.stdout).expect("utf8");
    assert!(verify_out.contains(r#""passed":true"#));
    assert!(verify_out.contains(r#""crc32_verified":true"#));

    let _ = fs::remove_dir_all(&dir);
}
