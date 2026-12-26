use taut_format::{
    BundleMetadata, EscapeAction, EscapePolicy, GraphNode, ShardRecord, ShardTable,
    SideEffectClass, StateGraph, TautBundle, ToolRecord, ToolRegistry, Transition,
    TransitionCondition, TransitionTarget, VectorEntry, VectorIndex,
};
use taut_router::{quantize_symmetric_i8, EscapeReason, FeatureEncoder};
use taut_runtime::{
    CoProcessorResponse, EscapeTrigger, ExecutionStatus, HarnessConfig, MockCoProcessor,
    MockToolExecutor, RegisterStore, RegisterValue, RuntimeError, StateMachineExecutor,
    ToolExecutionResult,
};

fn build_support_bundle() -> TautBundle {
    let dim = 64_u16;
    let encoder = FeatureEncoder::new(dim).expect("encoder");

    let q_triage = quantize_symmetric_i8(
        &encoder.encode_f32("inspect database outage incident logs and lookup service status"),
    )
    .expect("quantize triage");

    let metadata = BundleMetadata::new(
        "support-ops",
        "0.1.0",
        "0.1.0",
        1_700_000_000_000,
        vec!["incident-triage".to_string()],
    )
    .expect("metadata");

    let shards = ShardTable::new(vec![
        ShardRecord::standard(
            1,
            36,
            "Fetch current incident status for the reported service using the scoped status tool. Extract ticket_id and status registers only, keeping output concise and structured.",
        )
        .expect("shard 1"),
        ShardRecord::standard(
            2,
            34,
            "Summarize the resolved incident ticket status for the user using only the declared ticket_id and status registers without exposing raw diagnostic payloads.",
        )
        .expect("shard 2"),
        ShardRecord::minimal_guard(
            3,
            12,
            "Fallback guard: report that automated triage could not verify service status.",
        )
        .expect("shard 3"),
    ])
    .expect("shard table");

    let tools = ToolRegistry::new(vec![
        ToolRecord::new(
            10,
            "incident::fetch_status",
            br#"{"type":"object","properties":{"service":{"type":"string"}}}"#.to_vec(),
            SideEffectClass::ReadOnly,
        )
        .expect("tool 10"),
        ToolRecord::new(
            11,
            "incident::page_oncall",
            br#"{"type":"object","properties":{"ticket_id":{"type":"string"}}}"#.to_vec(),
            SideEffectClass::ExternalIrreversible,
        )
        .expect("tool 11"),
    ])
    .expect("tool registry");

    let vectors = VectorIndex::new(
        dim,
        vec![VectorEntry::new(1, q_triage.scale, 0.55, 10, q_triage.values).expect("vec 1")],
    )
    .expect("vector index");

    let graph = StateGraph::new(vec![
        GraphNode {
            node_id: 1,
            shard_id: 1,
            tool_ids: vec![10],
            register_reads: vec![],
            register_writes: vec!["ticket_id".to_string(), "status".to_string()],
            transitions: vec![
                Transition {
                    priority: 1,
                    condition: TransitionCondition::ToolSuccess,
                    target: TransitionTarget::Node(2),
                },
                Transition {
                    priority: 2,
                    condition: TransitionCondition::ToolFailure,
                    target: TransitionTarget::Node(1),
                },
            ],
            escape_policy: EscapePolicy::new(1, 0.70, EscapeAction::FallbackNode(3))
                .expect("policy 1"),
        },
        GraphNode {
            node_id: 2,
            shard_id: 2,
            tool_ids: vec![],
            register_reads: vec!["ticket_id".to_string(), "status".to_string()],
            register_writes: vec![],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(0, 0.60, EscapeAction::EscalateToLlm)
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
            escape_policy: EscapePolicy::new(0, 0.50, EscapeAction::Abort).expect("policy 3"),
        },
    ])
    .expect("state graph");

    TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("bundle")
}

#[test]
fn routes_at_zero_tokens_executes_multi_node_flow_and_prunes_raw_tool_output() {
    let bundle = build_support_bundle();
    let executor = StateMachineExecutor::new(&bundle, HarnessConfig::default()).expect("executor");

    let mut coprocessor = MockCoProcessor::new();
    coprocessor
        .enqueue_response(
            1,
            CoProcessorResponse::text("checking incident status")
                .with_tool_call(10, r#"{"service":"postgres"}"#),
        )
        .enqueue_response(
            2,
            CoProcessorResponse::text("Incident INC-900 is currently degraded."),
        );

    let mut tools = MockToolExecutor::new();
    tools.enqueue_result(
        10,
        ToolExecutionResult::success(
            10,
            "RAW_VERBOSE_STACK_TRACE_THAT_MUST_BE_PRUNED_IMMEDIATELY_ON_TRANSITION",
        )
        .with_extracted_register("ticket_id", "INC-900")
        .with_extracted_register("status", "degraded"),
    );

    let report = executor
        .run_turn(
            "inspect database outage incident logs and lookup service status",
            &mut coprocessor,
            &mut tools,
        )
        .expect("turn should complete");

    assert_eq!(report.routing_llm_tokens, 0);
    assert_eq!(report.entry_node_id, Some(1));
    assert_eq!(report.steps.len(), 2);
    assert!(report.steps[0].raw_tool_output_pruned);
    assert_eq!(report.steps[0].tool_executed, Some(10));
    assert_eq!(report.steps[0].tool_succeeded, Some(true));
    assert_eq!(
        report.status,
        ExecutionStatus::Completed {
            final_node_id: 2,
            output: "Incident INC-900 is currently degraded.".to_string(),
        }
    );

    // Verify node 2 received only declared registers, 0 tools, and zero raw tool output.
    let reqs = coprocessor.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].scoped_tools.len(), 1);
    assert_eq!(reqs[0].scoped_tools[0].tool_id, 10);
    assert!(reqs[1].scoped_tools.is_empty());
    assert_eq!(
        reqs[1].registers.get("ticket_id"),
        Some(&RegisterValue::from("INC-900"))
    );
    assert_eq!(
        reqs[1].registers.get("status"),
        Some(&RegisterValue::from("degraded"))
    );
    assert_eq!(reqs[1].registers.len(), 2);
}

#[test]
fn rejects_unauthorized_tool_call_and_undeclared_register_writes() {
    let bundle = build_support_bundle();
    let executor = StateMachineExecutor::new(&bundle, HarnessConfig::default()).expect("executor");

    // Node 1 only scopes tool 10; calling tool 11 must be rejected before tool dispatch.
    let mut bad_tool_cp = MockCoProcessor::new();
    bad_tool_cp.enqueue_response(
        1,
        CoProcessorResponse::text("paging oncall").with_tool_call(11, r#"{"ticket_id":"INC-1"}"#),
    );
    let mut tools = MockToolExecutor::new();
    let err = executor
        .run_from_node(
            1,
            "check db",
            RegisterStore::new(),
            &mut bad_tool_cp,
            &mut tools,
        )
        .expect_err("unauthorized tool must fail");
    assert_eq!(
        err,
        RuntimeError::UnauthorizedToolCall {
            node_id: 1,
            tool_id: 11,
        }
    );
    assert!(tools.recorded_calls().is_empty());

    // Node 2 declares no register_writes; writing a register must fail.
    let mut bad_reg_cp = MockCoProcessor::new();
    bad_reg_cp.enqueue_response(
        2,
        CoProcessorResponse::text("done").with_register_write("leaked", "value"),
    );
    let err = executor
        .run_from_node(
            2,
            "summarize",
            RegisterStore::new(),
            &mut bad_reg_cp,
            &mut tools,
        )
        .expect_err("undeclared register write must fail");
    assert_eq!(
        err,
        RuntimeError::UndeclaredRegisterWrite {
            node_id: 2,
            register: "leaked".to_string(),
        }
    );
}

#[test]
fn bounded_retry_exhaustion_routes_to_fallback_node() {
    let bundle = build_support_bundle();
    let executor = StateMachineExecutor::new(&bundle, HarnessConfig::default()).expect("executor");

    let mut coprocessor = MockCoProcessor::new();
    // Node 1 has max_retries = 1 => attempt 0 fails, attempt 1 fails -> FallbackNode(3).
    coprocessor
        .enqueue_response(
            1,
            CoProcessorResponse::text("try 1").with_tool_call(10, "{}"),
        )
        .enqueue_response(
            1,
            CoProcessorResponse::text("try 2").with_tool_call(10, "{}"),
        )
        .enqueue_response(
            3,
            CoProcessorResponse::text("Unable to verify service status automatically."),
        );

    let mut tools = MockToolExecutor::new();
    tools
        .enqueue_result(10, ToolExecutionResult::failure(10, "timeout 1"))
        .enqueue_result(10, ToolExecutionResult::failure(10, "timeout 2"));

    let report = executor
        .run_from_node(
            1,
            "check db",
            RegisterStore::new(),
            &mut coprocessor,
            &mut tools,
        )
        .expect("fallback should complete");

    assert_eq!(report.steps.len(), 3);
    assert_eq!(report.steps[0].attempt, 0);
    assert_eq!(report.steps[1].attempt, 1);
    assert_eq!(report.steps[2].node_id, 3);
    assert_eq!(
        report.status,
        ExecutionStatus::Completed {
            final_node_id: 3,
            output: "Unable to verify service status automatically.".to_string(),
        }
    );
}

#[test]
fn out_of_domain_query_and_low_confidence_step_trigger_escape_hatch() {
    let bundle = build_support_bundle();
    let executor = StateMachineExecutor::new(&bundle, HarnessConfig::default()).expect("executor");

    let mut coprocessor = MockCoProcessor::new();
    let mut tools = MockToolExecutor::new();

    // 1) Out-of-domain query escapes during zero-token local routing without invoking CoProcessor.
    let routing_escape = executor
        .run_turn(
            "bake sourdough cinnamon rolls with cream cheese frosting",
            &mut coprocessor,
            &mut tools,
        )
        .expect("routing escape should succeed");
    assert_eq!(routing_escape.routing_llm_tokens, 0);
    assert!(routing_escape.steps.is_empty());
    assert!(coprocessor.recorded_requests().is_empty());
    assert_eq!(
        routing_escape.status,
        ExecutionStatus::Escaped {
            trigger: EscapeTrigger::RoutingEscape(EscapeReason::BelowConfidenceThreshold),
            action: EscapeAction::EscalateToLlm,
            last_output: None,
        }
    );

    // 2) Low confidence on Node 2 (min_confidence 0.60, action EscalateToLlm) triggers escape hatch.
    coprocessor.enqueue_response(
        2,
        CoProcessorResponse::text("uncertain summary").with_confidence(0.35),
    );
    let step_escape = executor
        .run_from_node(
            2,
            "summarize",
            RegisterStore::new(),
            &mut coprocessor,
            &mut tools,
        )
        .expect("confidence escape should succeed");
    assert_eq!(
        step_escape.status,
        ExecutionStatus::Escaped {
            trigger: EscapeTrigger::ConfidenceBelowThreshold {
                node_id: 2,
                confidence: 0.35,
                min_confidence: 0.60,
            },
            action: EscapeAction::EscalateToLlm,
            last_output: Some("uncertain summary".to_string()),
        }
    );
}
