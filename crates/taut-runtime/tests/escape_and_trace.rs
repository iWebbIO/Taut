use taut_format::{
    BundleMetadata, EscapeAction, EscapePolicy, GraphNode, ShardRecord, ShardTable,
    SideEffectClass, StateGraph, TautBundle, ToolRecord, ToolRegistry, Transition,
    TransitionCondition, TransitionTarget, VectorEntry, VectorIndex,
};
use taut_router::{quantize_symmetric_i8, EscapeReason, FeatureEncoder};
use taut_runtime::{
    CoProcessorResponse, EscapeResolution, EscapeTrigger, ExecutionStatus, HarnessConfig,
    MockCoProcessor, MockEscapeHandler, MockToolExecutor, RegisterStore, StateMachineExecutor,
    ToolExecutionResult, TraceEventKind,
};

fn build_escape_bundle() -> TautBundle {
    let dim = 64_u16;
    let encoder = FeatureEncoder::new(dim).expect("encoder");
    let q_ops = quantize_symmetric_i8(
        &encoder.encode_f32("inspect cluster health metrics and restart degraded worker pods"),
    )
    .expect("quantize ops");

    let metadata = BundleMetadata::new(
        "cluster-ops",
        "0.3.0",
        "0.1.0",
        1_700_000_000_000,
        vec!["cluster-ops".into()],
    )
    .expect("metadata");

    let shards = ShardTable::new(vec![
        ShardRecord::standard(
            1,
            34,
            "Query cluster health metrics using ops::fetch_metrics. Extract cluster_state register and keep output concise for deterministic routing.",
        )
        .expect("shard 1"),
        ShardRecord::standard(
            2,
            32,
            "Summarize cluster health using the declared cluster_state register without leaking raw monitoring payloads.",
        )
        .expect("shard 2"),
        ShardRecord::minimal_guard(
            3,
            10,
            "Fallback guard node for degraded tool execution.",
        )
        .expect("shard 3"),
    ])
    .expect("shards");

    let tools = ToolRegistry::new(vec![ToolRecord::new(
        10,
        "ops::fetch_metrics",
        br#"{"cluster":"string"}"#.to_vec(),
        SideEffectClass::ReadOnly,
    )
    .expect("tool 10")])
    .expect("tools");

    let vectors = VectorIndex::new(
        dim,
        vec![VectorEntry::new(1, q_ops.scale, 0.55, 10, q_ops.values).expect("vec ops")],
    )
    .expect("vectors");

    let graph = StateGraph::new(vec![
        GraphNode {
            node_id: 1,
            shard_id: 1,
            tool_ids: vec![10],
            register_reads: vec![],
            register_writes: vec!["cluster_state".into()],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::ToolSuccess,
                target: TransitionTarget::Node(2),
            }],
            escape_policy: EscapePolicy::new(1, 0.70, EscapeAction::EscalateToLlm)
                .expect("policy 1"),
        },
        GraphNode {
            node_id: 2,
            shard_id: 2,
            tool_ids: vec![],
            register_reads: vec!["cluster_state".into()],
            register_writes: vec![],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(0, 0.70, EscapeAction::FallbackNode(3))
                .expect("policy 2"),
        },
        GraphNode {
            node_id: 3,
            shard_id: 3,
            tool_ids: vec![],
            register_reads: vec![],
            register_writes: vec![],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::Terminal,
            }],
            // Intentionally points back to node 2 to test EscapeController cycle breaking!
            escape_policy: EscapePolicy::new(0, 0.80, EscapeAction::FallbackNode(2))
                .expect("policy 3"),
        },
    ])
    .expect("graph");

    TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("bundle")
}

#[test]
fn low_routing_confidence_escalates_to_escape_handler_with_zero_routing_tokens_and_trace() {
    let bundle = build_escape_bundle();
    let executor = StateMachineExecutor::new(&bundle, HarnessConfig::default()).expect("executor");

    let mut cp = MockCoProcessor::new();
    let mut tools = MockToolExecutor::new();
    let mut escape_handler = MockEscapeHandler::new();
    escape_handler.enqueue_resolution(EscapeResolution::new(
        "Handled via broader LLM reasoning.",
        420,
    ));

    let report = executor
        .run_turn_with_escape(
            "recommend a three day hiking itinerary in patagonia",
            &mut cp,
            &mut tools,
            &mut escape_handler,
        )
        .expect("escalation should succeed");

    assert_eq!(report.routing_llm_tokens, 0);
    assert!(report.steps.is_empty());
    assert!(cp.recorded_requests().is_empty());
    assert_eq!(
        report.status,
        ExecutionStatus::Escalated {
            trigger: EscapeTrigger::RoutingEscape(EscapeReason::BelowConfidenceThreshold),
            output: "Handled via broader LLM reasoning.".to_string(),
            escalation_tokens: 420,
        }
    );
    assert_eq!(escape_handler.recorded_requests().len(), 1);
    assert_eq!(report.trace.budget.idle_context_tokens, 0);
    assert_eq!(report.trace.budget.routing_llm_tokens, 0);
    assert_eq!(report.trace.budget.escalation_llm_tokens, 420);

    let ndjson = report.trace.to_json_lines();
    assert!(ndjson.contains(r#""event":"local_route""#));
    assert!(ndjson.contains(r#""event":"escape_triggered""#));
    assert!(ndjson.contains(r#""escalation_tokens":420"#));
    assert!(ndjson.contains(r#""event":"budget_summary""#));
}

#[test]
fn unexpected_tool_schema_failure_retries_boundedly_then_escalates_cleanly() {
    let bundle = build_escape_bundle();
    let executor = StateMachineExecutor::new(&bundle, HarnessConfig::default()).expect("executor");

    let mut cp = MockCoProcessor::new();
    cp.enqueue_response(
        1,
        CoProcessorResponse::text("fetching metrics attempt 1").with_tool_call(10, "{}"),
    )
    .enqueue_response(
        1,
        CoProcessorResponse::text("fetching metrics attempt 2").with_tool_call(10, "{}"),
    );

    let mut tools = MockToolExecutor::new();
    tools
        .enqueue_error(10, "schema mismatch: missing cluster field")
        .enqueue_error(10, "schema mismatch: invalid JSON payload");

    let mut escape_handler = MockEscapeHandler::new();
    escape_handler.enqueue_resolution(EscapeResolution::new(
        "Escalated after repeated tool schema failure.",
        310,
    ));

    let report = executor
        .run_turn_with_escape(
            "inspect cluster health metrics and restart degraded worker pods",
            &mut cp,
            &mut tools,
            &mut escape_handler,
        )
        .expect("unexpected tool failure should escalate cleanly");

    assert_eq!(report.steps.len(), 2);
    assert_eq!(report.steps[0].attempt, 0);
    assert_eq!(report.steps[1].attempt, 1);
    assert_eq!(
        report.status,
        ExecutionStatus::Escalated {
            trigger: EscapeTrigger::UnexpectedToolFailure {
                node_id: 1,
                tool_id: 10,
                detail: "schema mismatch: invalid JSON payload".to_string(),
            },
            output: "Escalated after repeated tool schema failure.".to_string(),
            escalation_tokens: 310,
        }
    );
    assert_eq!(report.trace.budget.escalation_llm_tokens, 310);
    assert!(report.trace.budget.total_shard_tokens == 68);
}

#[test]
fn fallback_cycle_is_broken_by_escape_controller_and_trace_records_pruning_savings() {
    let bundle = build_escape_bundle();
    let executor = StateMachineExecutor::new(&bundle, HarnessConfig::default()).expect("executor");

    let mut cp = MockCoProcessor::new();
    cp.enqueue_response(
        1,
        CoProcessorResponse::text("fetched metrics").with_tool_call(10, r#"{"cluster":"prod"}"#),
    )
    // Node 2 has low confidence -> jumps to FallbackNode(3).
    .enqueue_response(
        2,
        CoProcessorResponse::text("uncertain").with_confidence(0.40),
    )
    // Node 3 also has low confidence and points back to FallbackNode(2) -> controller must break cycle and escalate!
    .enqueue_response(
        3,
        CoProcessorResponse::text("still uncertain").with_confidence(0.30),
    );

    let mut tools = MockToolExecutor::new();
    tools.enqueue_result(
        10,
        ToolExecutionResult::success(10, "metric=cpu_load host=node-1 value=0.82 ".repeat(40))
            .with_extracted_register("cluster_state", "degraded"),
    );

    let mut escape_handler = MockEscapeHandler::new();
    escape_handler.enqueue_resolution(EscapeResolution::new(
        "Escalated cleanly after fallback loop guard triggered.",
        260,
    ));

    let report = executor
        .run_from_node_with_escape(
            1,
            "inspect cluster",
            RegisterStore::new(),
            &mut cp,
            &mut tools,
            &mut escape_handler,
        )
        .expect("fallback cycle should escalate cleanly");

    assert!(matches!(
        report.status,
        ExecutionStatus::Escalated {
            escalation_tokens: 260,
            ..
        }
    ));
    assert!(report.trace.events.iter().any(|e| matches!(
        e.kind,
        TraceEventKind::FallbackTransition {
            from_node_id: 2,
            to_node_id: 3,
            ..
        }
    )));
    assert!(report.trace.budget.total_pruned_bytes > 1_000);
    assert!(report.trace.budget.net_pruning_tokens_saved > 150);
    assert_eq!(report.trace.budget.escalation_llm_tokens, 260);
    assert!(report
        .trace
        .to_summary_text()
        .contains("idle_tokens=0 routing_tokens=0"));
}
