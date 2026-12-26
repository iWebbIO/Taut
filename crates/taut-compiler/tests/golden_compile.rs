use taut_compiler::{compile_sources, CompileError, CompileOptions, MergeError};
use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS, MAGIC};
use taut_router::{QuantizedRouter, RouteDecision};

const BILLING_FIXTURE: &str = r#"
[skill]
name = "billing"
version = "1.0.0"
entry_node = "triage"

[[triggers]]
phrase = "refund my billing invoice charge"
target_node = "triage"
min_confidence = 0.45
priority = 1

[[triggers]]
phrase = "issue full refund to original card"
target_node = "issue_refund"
scope_node = "triage"
min_confidence = 0.40
priority = 1

[[shards]]
id = "triage_shard"
tokens = 42
prompt = "Look up the billing invoice using lookup_invoice and verify whether the charge is eligible for refund."

[[shards]]
id = "refund_shard"
tokens = 45
prompt = "Process the verified refund using submit_refund and record the resulting refund_id in state memory."

[[tools]]
name = "lookup_invoice"
side_effect = "read_only"
schema = '{"type":"object","properties":{"invoice_id":{"type":"string"}},"required":["invoice_id"]}'

[[tools]]
name = "submit_refund"
side_effect = "state_mutating"
schema = '{"type":"object","properties":{"invoice_id":{"type":"string"}},"required":["invoice_id"]}'

[[nodes]]
id = "triage"
shard = "triage_shard"
tools = ["lookup_invoice"]
register_writes = ["invoice_id", "eligible"]
max_retries = 1
min_confidence = 0.70
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:issue_refund"

[[nodes.transitions]]
priority = 2
condition = "tool_failure"
target = "escape_hatch"

[[nodes]]
id = "issue_refund"
shard = "refund_shard"
tools = ["submit_refund"]
register_reads = ["invoice_id"]
register_writes = ["refund_id"]

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"
"#;

const SHIPPING_FIXTURE: &str = r#"
[skill]
name = "shipping"
version = "1.0.0"
entry_node = "track"

[[triggers]]
phrase = "track my package courier delivery status"
target_node = "track"
min_confidence = 0.45
priority = 1

[[shards]]
id = "track_shard"
tokens = 40
prompt = "Query the parcel carrier using fetch_tracking and report the current delivery ETA concisely."

[[tools]]
name = "fetch_tracking"
side_effect = "read_only"
schema = '{"type":"object","properties":{"tracking_id":{"type":"string"}},"required":["tracking_id"]}'

[[nodes]]
id = "track"
shard = "track_shard"
tools = ["fetch_tracking"]
register_writes = ["carrier_eta"]

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"
"#;

#[test]
fn golden_multi_skill_compile_is_byte_deterministic_and_routes_end_to_end() {
    let opts = CompileOptions::new("customer-ops", "1.0.0");

    let first = compile_sources(&[BILLING_FIXTURE, SHIPPING_FIXTURE], &opts)
        .expect("first compile should succeed");
    let second = compile_sources(&[BILLING_FIXTURE, SHIPPING_FIXTURE], &opts)
        .expect("second compile should succeed");

    assert_eq!(first.bytes, second.bytes);
    assert_eq!(&first.bytes[..4], &MAGIC);

    let decoded = TautBundle::decode(&first.bytes).expect("decoded .taut bundle must be valid");
    assert_eq!(decoded, first.bundle);

    let summary = decoded.summary();
    assert_eq!(summary.skill_count, 2);
    assert_eq!(summary.shard_count, 3);
    assert_eq!(summary.tool_count, 3);
    assert_eq!(summary.vector_count, 3);
    assert_eq!(summary.node_count, 3);
    assert_eq!(summary.idle_context_tokens, IDLE_CONTEXT_TOKENS);

    let router =
        QuantizedRouter::from_bundle(&decoded).expect("router should load from compiled bundle");

    let billing_triage_id = first.symbols.node_ids["billing::triage"];
    let billing_refund_id = first.symbols.node_ids["billing::issue_refund"];
    let shipping_track_id = first.symbols.node_ids["shipping::track"];

    let billing_trace = router
        .route_with_trace("please refund my billing invoice charge", 3)
        .expect("route billing");
    assert_eq!(billing_trace.llm_tokens_used, 0);
    assert!(matches!(
        billing_trace.decision,
        RouteDecision::Matched { target_node_id, .. } if target_node_id == billing_triage_id
    ));

    let hier_trace = router
        .route_hierarchical_with_trace(
            "refund my billing invoice charge and issue full refund to original card",
            3,
        )
        .expect("hierarchical route");
    assert_eq!(hier_trace.llm_tokens_used, 0);
    assert!(matches!(
        hier_trace.final_decision,
        RouteDecision::Matched { target_node_id, .. } if target_node_id == billing_refund_id
    ));

    let shipping_trace = router
        .route_with_trace("track my package courier delivery status", 3)
        .expect("route shipping");
    assert_eq!(shipping_trace.llm_tokens_used, 0);
    assert!(matches!(
        shipping_trace.decision,
        RouteDecision::Matched { target_node_id, .. } if target_node_id == shipping_track_id
    ));

    let ood_trace = router
        .route_with_trace("quantum entanglement photosynthesis poem", 3)
        .expect("route ood");
    assert_eq!(ood_trace.llm_tokens_used, 0);
    assert!(matches!(
        ood_trace.decision,
        RouteDecision::EscapeHatch { .. }
    ));
}

#[test]
fn pipeline_surfaces_parse_validation_and_collision_errors() {
    let opts = CompileOptions::new("error-suite", "0.1.0");

    let parse_err = compile_sources(&["not valid toml = = ="], &opts)
        .expect_err("invalid syntax must fail at parse stage");
    assert!(matches!(
        parse_err,
        CompileError::Parse {
            source_index: 0,
            ..
        }
    ));

    let colliding_skill = r#"
[skill]
name = "dup-billing"
version = "1.0.0"
entry_node = "entry"

[[triggers]]
phrase = "refund my billing invoice charge"
target_node = "entry"
priority = 1

[[shards]]
id = "s1"
tokens = 38
prompt = "Duplicate refund handler competing with billing triage."

[[nodes]]
id = "entry"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;

    let collision_err = compile_sources(&[BILLING_FIXTURE, colliding_skill], &opts)
        .expect_err("colliding triggers must fail at merge stage");
    assert!(matches!(
        collision_err,
        CompileError::Merge(MergeError::TriggerCollisions(_))
    ));
}
