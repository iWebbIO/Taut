#![forbid(unsafe_code)]
#![deny(warnings)]

use taut_format::{
    BundleMetadata, EscapeAction, EscapePolicy, GraphNode, ShardRecord, ShardTable,
    SideEffectClass, StateGraph, TautBundle, ToolRecord, ToolRegistry, Transition,
    TransitionCondition, TransitionTarget, VectorEntry, VectorIndex,
};
use taut_router::{quantize_symmetric_i8, FeatureEncoder};
use taut_runtime::{
    parse_trace_ndjson, CoProcessorResponse, HarnessConfig, MockCoProcessor, MockToolExecutor,
    RegisterValue, RuntimeError, StateMachineExecutor, ToolExecutionResult, ToolPolicy,
    TraceEventKind,
};

fn build_refund_bundle() -> TautBundle {
    let dim = 64_u16;
    let encoder = FeatureEncoder::new(dim).expect("encoder");
    let q =
        quantize_symmetric_i8(&encoder.encode_f32("refund duplicate customer charge immediately"))
            .expect("quantize");

    let metadata = BundleMetadata::new(
        "billing-policy",
        "0.6.0",
        "0.1.0",
        0,
        vec!["billing_ops".to_string()],
    )
    .expect("metadata");

    let shards = ShardTable::new(vec![ShardRecord::standard(
        1,
        36,
        "Verify invoice details and invoke submit_refund once. Write only compact status register and immediately prune raw gateway responses on state transition.",
    )
    .expect("shard")])
    .expect("shards");

    let tools = ToolRegistry::new(vec![ToolRecord::new(
        10,
        "billing_ops::submit_refund",
        br#"{"type":"object","properties":{"id":{"type":"string"}}}"#.to_vec(),
        SideEffectClass::ExternalIrreversible,
    )
    .expect("tool")])
    .expect("tools");

    let vectors = VectorIndex::new(
        dim,
        vec![VectorEntry::new(1, q.scale, 0.50, 10, q.values).expect("vec")],
    )
    .expect("vectors");

    let graph = StateGraph::new(vec![GraphNode {
        node_id: 1,
        shard_id: 1,
        tool_ids: vec![10],
        register_reads: vec![],
        register_writes: vec!["status".to_string()],
        transitions: vec![Transition {
            priority: 1,
            condition: TransitionCondition::ToolSuccess,
            target: TransitionTarget::Terminal,
        }],
        escape_policy: EscapePolicy::new(0, 0.60, EscapeAction::Abort).expect("ep"),
    }])
    .expect("graph");

    TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("bundle")
}

#[test]
fn runtime_tool_policy_blocks_denied_side_effect_and_emits_ndjson_trace_event() {
    let bundle = build_refund_bundle();
    let mut policy = ToolPolicy::new();
    policy.deny_side_effect(SideEffectClass::ExternalIrreversible);

    let executor = StateMachineExecutor::new(&bundle, HarnessConfig::default())
        .expect("executor")
        .with_tool_policy(policy);

    let mut coproc = MockCoProcessor::new();
    coproc.enqueue_response(
        1,
        CoProcessorResponse::text("refunding")
            .with_confidence(0.99)
            .with_tool_call(10, r#"{"id":"inv-1"}"#),
    );
    let mut tools = MockToolExecutor::new();
    tools.enqueue_result(
        10,
        ToolExecutionResult::success(10, r#"{"refund":"rf_1"}"#)
            .with_extracted_register("status", RegisterValue::Text("refunded".to_string())),
    );

    let err = executor
        .run_turn(
            "refund duplicate customer charge immediately",
            &mut coproc,
            &mut tools,
        )
        .expect_err("denied side effect must block execution");

    assert!(
        tools.recorded_calls().is_empty(),
        "blocked tool must never be invoked"
    );

    match err {
        RuntimeError::ToolPolicyViolation {
            tool_name,
            reason,
            trace,
            ..
        } => {
            assert_eq!(tool_name, "billing_ops::submit_refund");
            assert!(reason.contains("external_irreversible"));
            assert!(trace.events.iter().any(|ev| matches!(
                &ev.kind,
                TraceEventKind::ToolPolicyBlocked { tool_name: tn, .. }
                    if tn == "billing_ops::submit_refund"
            )));
            let ndjson = trace.to_json_lines();
            assert!(ndjson.contains(r#""event":"tool_policy_blocked""#));
            let parsed = parse_trace_ndjson(&ndjson).expect("parse blocked trace NDJSON");
            assert_eq!(parsed.events.len(), trace.events.len());
        }
        other => panic!("expected ToolPolicyViolation, got {other:?}"),
    }
}

#[test]
fn runtime_tool_policy_allowlist_permits_listed_tool_and_blocks_others() {
    let bundle = build_refund_bundle();

    // Allowlist excluding billing_ops::submit_refund -> blocked
    let mut strict_policy = ToolPolicy::new();
    strict_policy.allow_tool("billing_ops::lookup_invoice");
    let blocked_exec = StateMachineExecutor::new(&bundle, HarnessConfig::default())
        .expect("executor")
        .with_tool_policy(strict_policy);
    let mut coproc = MockCoProcessor::new();
    coproc.enqueue_response(
        1,
        CoProcessorResponse::text("refunding")
            .with_confidence(0.99)
            .with_tool_call(10, r#"{"id":"inv-1"}"#),
    );
    let mut tools = MockToolExecutor::new();
    let err = blocked_exec
        .run_turn(
            "refund duplicate customer charge immediately",
            &mut coproc,
            &mut tools,
        )
        .expect_err("non-allowlisted tool must be blocked");
    assert!(matches!(err, RuntimeError::ToolPolicyViolation { .. }));
    assert!(tools.recorded_calls().is_empty());

    // Allowlist including billing_ops::submit_refund -> succeeds
    let mut allow_policy = ToolPolicy::new();
    allow_policy.allow_tool("billing_ops::submit_refund");
    let allowed_exec = StateMachineExecutor::new(&bundle, HarnessConfig::default())
        .expect("executor")
        .with_tool_policy(allow_policy);
    let mut coproc2 = MockCoProcessor::new();
    coproc2.enqueue_response(
        1,
        CoProcessorResponse::text("refunding")
            .with_confidence(0.99)
            .with_tool_call(10, r#"{"id":"inv-1"}"#),
    );
    let mut tools2 = MockToolExecutor::new();
    tools2.enqueue_result(
        10,
        ToolExecutionResult::success(10, r#"{"refund":"rf_1"}"#)
            .with_extracted_register("status", RegisterValue::Text("refunded".to_string())),
    );
    let report = allowed_exec
        .run_turn(
            "refund duplicate customer charge immediately",
            &mut coproc2,
            &mut tools2,
        )
        .expect("allowlisted tool should execute");
    assert_eq!(tools2.recorded_calls().len(), 1);
    assert_eq!(report.trace.budget.idle_context_tokens, 0);
}
