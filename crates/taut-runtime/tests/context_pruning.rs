use taut_format::{
    BundleMetadata, EscapeAction, EscapePolicy, GraphNode, ShardRecord, ShardTable,
    SideEffectClass, StateGraph, TautBundle, ToolRecord, ToolRegistry, Transition,
    TransitionCondition, TransitionTarget, VectorEntry, VectorIndex, MAX_SHARD_TOKENS,
    MAX_TOOLS_PER_NODE,
};
use taut_router::{quantize_symmetric_i8, FeatureEncoder};
use taut_runtime::{
    idle_context_overhead, CoProcessorResponse, ExecutionStatus, HarnessConfig, MockCoProcessor,
    MockToolExecutor, StateMachineExecutor, ToolExecutionResult,
};

fn build_multi_tool_bundle() -> TautBundle {
    let dim = 64_u16;
    let encoder = FeatureEncoder::new(dim).expect("encoder");
    let q_deploy = quantize_symmetric_i8(
        &encoder.encode_f32("audit production kubernetes rollout logs and verify canary status"),
    )
    .expect("quantize deploy");
    let q_billing = quantize_symmetric_i8(
        &encoder.encode_f32("refund customer invoice and update stripe billing subscription"),
    )
    .expect("quantize billing");

    let metadata = BundleMetadata::new(
        "ops-and-billing",
        "0.2.0",
        "0.1.0",
        1_700_000_000_000,
        vec!["deploy-audit".into(), "billing-ops".into()],
    )
    .expect("metadata");

    let shards = ShardTable::new(vec![
        ShardRecord::standard(
            1,
            34,
            "Fetch rollout telemetry using deploy::fetch_logs. Extract only release_id and health registers for the next verification step.",
        )
        .expect("shard 1"),
        ShardRecord::standard(
            2,
            34,
            "Verify canary status using deploy::check_canary with the release_id register. Record canary_ok and keep output concise.",
        )
        .expect("shard 2"),
        ShardRecord::standard(
            3,
            32,
            "Summarize rollout audit outcome for release_id using health and canary_ok registers without raw telemetry payloads.",
        )
        .expect("shard 3"),
        ShardRecord::standard(
            4,
            34,
            "INACTIVE_BILLING_SHARD_SENTINEL: Process customer refund requests through billing::refund_invoice and billing::update_ledger.",
        )
        .expect("shard 4"),
    ])
    .expect("shards");

    let tools = ToolRegistry::new(vec![
        ToolRecord::new(
            10,
            "deploy::fetch_logs",
            br#"{"cluster":"string","limit":"integer"}"#.to_vec(),
            SideEffectClass::ReadOnly,
        )
        .expect("tool 10"),
        ToolRecord::new(
            11,
            "deploy::check_canary",
            br#"{"release_id":"string"}"#.to_vec(),
            SideEffectClass::ReadOnly,
        )
        .expect("tool 11"),
        ToolRecord::new(
            20,
            "billing::refund_invoice",
            br#"{"INACTIVE_BILLING_TOOL_SCHEMA":true,"invoice_id":"string"}"#.to_vec(),
            SideEffectClass::ExternalIrreversible,
        )
        .expect("tool 20"),
        ToolRecord::new(
            21,
            "billing::update_ledger",
            br#"{"INACTIVE_LEDGER_TOOL_SCHEMA":true,"amount":"number"}"#.to_vec(),
            SideEffectClass::StateMutating,
        )
        .expect("tool 21"),
    ])
    .expect("tools");

    let vectors = VectorIndex::new(
        dim,
        vec![
            VectorEntry::new(1, q_deploy.scale, 0.55, 10, q_deploy.values).expect("vec deploy"),
            VectorEntry::new(4, q_billing.scale, 0.55, 10, q_billing.values).expect("vec billing"),
        ],
    )
    .expect("vectors");

    let graph = StateGraph::new(vec![
        GraphNode {
            node_id: 1,
            shard_id: 1,
            tool_ids: vec![10],
            register_reads: vec![],
            register_writes: vec!["release_id".into(), "health".into()],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::ToolSuccess,
                target: TransitionTarget::Node(2),
            }],
            escape_policy: EscapePolicy::new(1, 0.60, EscapeAction::Abort).expect("policy 1"),
        },
        GraphNode {
            node_id: 2,
            shard_id: 2,
            tool_ids: vec![11],
            register_reads: vec!["release_id".into()],
            register_writes: vec!["canary_ok".into()],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::ToolSuccess,
                target: TransitionTarget::Node(3),
            }],
            escape_policy: EscapePolicy::new(1, 0.60, EscapeAction::Abort).expect("policy 2"),
        },
        GraphNode {
            node_id: 3,
            shard_id: 3,
            tool_ids: vec![],
            register_reads: vec!["release_id".into(), "health".into(), "canary_ok".into()],
            register_writes: vec![],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(0, 0.60, EscapeAction::Abort).expect("policy 3"),
        },
        GraphNode {
            node_id: 4,
            shard_id: 4,
            tool_ids: vec![20, 21],
            register_reads: vec![],
            register_writes: vec![],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(0, 0.60, EscapeAction::Abort).expect("policy 4"),
        },
    ])
    .expect("graph");

    TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("bundle")
}

#[test]
fn jit_assembler_isolates_per_node_context_and_pruner_eliminates_raw_tool_outputs() {
    assert_eq!(idle_context_overhead(), 0);

    let bundle = build_multi_tool_bundle();
    let executor = StateMachineExecutor::new(&bundle, HarnessConfig::default()).expect("executor");

    let raw_log_sentinel = "RAW_K8S_LOG_DUMP_SENTINEL_9918273645";
    let raw_canary_sentinel = "RAW_CANARY_METRIC_JSON_SENTINEL_554433";
    let large_raw_logs = format!(
        "{raw_log_sentinel} {}",
        "pod=api-7f8b status=200 latency_ms=14 ".repeat(60)
    );
    let large_raw_canary = format!(
        "{raw_canary_sentinel} {}",
        "bucket=p99 value=0.012 ok=true ".repeat(45)
    );

    let mut coprocessor = MockCoProcessor::new();
    coprocessor
        .enqueue_response(
            1,
            CoProcessorResponse::text("fetching logs")
                .with_tool_call(10, r#"{"cluster":"prod","limit":500}"#),
        )
        .enqueue_response(
            2,
            CoProcessorResponse::text("checking canary")
                .with_tool_call(11, r#"{"release_id":"rel-2026-12"}"#),
        )
        .enqueue_response(
            3,
            CoProcessorResponse::text("Release rel-2026-12 is healthy and canary passed."),
        );

    let mut tools = MockToolExecutor::new();
    tools
        .enqueue_result(
            10,
            ToolExecutionResult::success(10, large_raw_logs)
                .with_extracted_register("release_id", "rel-2026-12")
                .with_extracted_register("health", "green"),
        )
        .enqueue_result(
            11,
            ToolExecutionResult::success(11, large_raw_canary)
                .with_extracted_register("canary_ok", true),
        );

    let report = executor
        .run_turn(
            "audit production kubernetes rollout logs and verify canary status",
            &mut coprocessor,
            &mut tools,
        )
        .expect("turn should succeed");

    assert_eq!(report.routing_llm_tokens, 0);
    assert_eq!(
        report.status,
        ExecutionStatus::Completed {
            final_node_id: 3,
            output: "Release rel-2026-12 is healthy and canary passed.".to_string(),
        }
    );

    let reqs = coprocessor.recorded_requests();
    assert_eq!(reqs.len(), 3);

    // Every step stays strictly within shard and scoped-tool budgets and never leaks inactive skills.
    for req in reqs {
        assert!(req.shard_token_count <= MAX_SHARD_TOKENS);
        assert!(req.scoped_tools.len() <= MAX_TOOLS_PER_NODE);
        assert!(!req
            .assembled_prompt
            .contains("INACTIVE_BILLING_SHARD_SENTINEL"));
        assert!(!req
            .assembled_prompt
            .contains("INACTIVE_BILLING_TOOL_SCHEMA"));
        assert!(!req.assembled_prompt.contains("INACTIVE_LEDGER_TOOL_SCHEMA"));
        assert!(!req.assembled_prompt.contains("billing::refund_invoice"));
    }

    // Node 1 sees only deploy::fetch_logs and zero registers.
    assert!(reqs[0].assembled_prompt.contains("deploy::fetch_logs"));
    assert!(!reqs[0].assembled_prompt.contains("deploy::check_canary"));
    assert!(reqs[0].registers.is_empty());

    // Node 2 sees only deploy::check_canary and declared read `release_id` (NOT `health` or raw logs).
    assert!(reqs[1].assembled_prompt.contains("deploy::check_canary"));
    assert!(!reqs[1].assembled_prompt.contains("deploy::fetch_logs"));
    assert!(reqs[1]
        .assembled_prompt
        .contains("release_id = rel-2026-12"));
    assert!(!reqs[1].assembled_prompt.contains("health = green"));
    assert!(!reqs[1].assembled_prompt.contains(raw_log_sentinel));

    // Node 3 sees 0 tools, all 3 declared reads, and zero raw intermediate tool outputs.
    assert!(reqs[2].scoped_tools.is_empty());
    assert!(reqs[2]
        .assembled_prompt
        .contains("release_id = rel-2026-12"));
    assert!(reqs[2].assembled_prompt.contains("health = green"));
    assert!(reqs[2].assembled_prompt.contains("canary_ok = true"));
    assert!(!reqs[2].assembled_prompt.contains(raw_log_sentinel));
    assert!(!reqs[2].assembled_prompt.contains(raw_canary_sentinel));

    // Pruning telemetry proves both raw payloads were dropped with substantial token savings.
    assert_eq!(report.pruning_stats.pruned_events, 2);
    assert_eq!(report.pruning_stats.records.len(), 2);
    assert!(report.pruning_stats.total_pruned_bytes > 3_000);
    assert!(report.pruning_stats.net_tokens_saved() > 400);
    for step in &report.steps {
        assert!(step.prompt_tokens >= usize::from(step.shard_tokens));
    }
}
