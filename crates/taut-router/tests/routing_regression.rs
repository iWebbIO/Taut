use std::time::Instant;

use taut_format::{VectorEntry, VectorIndex};
use taut_router::{
    EscapeReason, FeatureEncoder, QuantizedRouter, RouteDecision, DEFAULT_VECTOR_DIM,
};

const NODE_BILLING_ROOT: u32 = 100;
const NODE_BILLING_REFUND: u32 = 101;
const NODE_BILLING_INVOICE: u32 = 102;
const NODE_BILLING_CANCEL: u32 = 103;

const NODE_GITHUB_ROOT: u32 = 200;
const NODE_GITHUB_LIST_PRS: u32 = 201;
const NODE_GITHUB_MERGE_PR: u32 = 202;

const NODE_SUPPORT_PASSWORD: u32 = 300;

fn root_entry(
    enc: &FeatureEncoder,
    target_node_id: u32,
    phrase: &str,
    min_confidence: f32,
) -> VectorEntry {
    let q = enc.encode_quantized(phrase);
    VectorEntry::new(target_node_id, q.scale, min_confidence, 1, q.values).unwrap()
}

fn sub_entry(
    enc: &FeatureEncoder,
    scope_node_id: u32,
    target_node_id: u32,
    phrase: &str,
    min_confidence: f32,
) -> VectorEntry {
    let q = enc.encode_quantized(phrase);
    VectorEntry::scoped(
        scope_node_id,
        target_node_id,
        q.scale,
        min_confidence,
        1,
        q.values,
    )
    .unwrap()
}

fn build_multi_skill_index() -> VectorIndex {
    let enc = FeatureEncoder::new(DEFAULT_VECTOR_DIM).unwrap();
    let entries = vec![
        // Root-level skill dispatch vectors.
        root_entry(
            &enc,
            NODE_BILLING_ROOT,
            "billing refund damaged order invoice receipt cancel subscription plan",
            0.35,
        ),
        root_entry(
            &enc,
            NODE_GITHUB_ROOT,
            "github repository pull request review diff merge branch commit",
            0.35,
        ),
        root_entry(
            &enc,
            NODE_SUPPORT_PASSWORD,
            "reset account password login locked two factor authentication",
            0.55,
        ),
        // Billing sub-rule table (scoped under NODE_BILLING_ROOT).
        sub_entry(
            &enc,
            NODE_BILLING_ROOT,
            NODE_BILLING_REFUND,
            "issue refund for damaged broken order shipment",
            0.40,
        ),
        sub_entry(
            &enc,
            NODE_BILLING_ROOT,
            NODE_BILLING_INVOICE,
            "download pdf invoice receipt billing statement",
            0.40,
        ),
        sub_entry(
            &enc,
            NODE_BILLING_ROOT,
            NODE_BILLING_CANCEL,
            "cancel monthly subscription renewal plan",
            0.40,
        ),
        // GitHub sub-rule table (scoped under NODE_GITHUB_ROOT).
        sub_entry(
            &enc,
            NODE_GITHUB_ROOT,
            NODE_GITHUB_LIST_PRS,
            "list open github pull requests awaiting review",
            0.40,
        ),
        sub_entry(
            &enc,
            NODE_GITHUB_ROOT,
            NODE_GITHUB_MERGE_PR,
            "merge approved pull request branch into main",
            0.40,
        ),
    ];

    VectorIndex::new(DEFAULT_VECTOR_DIM, entries).unwrap()
}

#[test]
fn hierarchical_multi_skill_accuracy_and_scope_isolation() {
    let index = build_multi_skill_index();
    let router = QuantizedRouter::new(&index).unwrap();

    let cases = [
        (
            "please issue a refund for my damaged order",
            NODE_BILLING_REFUND,
            2,
        ),
        (
            "send me a pdf invoice receipt for last month",
            NODE_BILLING_INVOICE,
            2,
        ),
        (
            "cancel my monthly subscription plan before renewal",
            NODE_BILLING_CANCEL,
            2,
        ),
        (
            "list all open github pull requests needing review",
            NODE_GITHUB_LIST_PRS,
            2,
        ),
        (
            "merge the approved pull request branch into main",
            NODE_GITHUB_MERGE_PR,
            2,
        ),
        (
            "reset my account password because login is locked",
            NODE_SUPPORT_PASSWORD,
            1,
        ),
    ];

    for (utterance, expected_leaf, expected_hops) in cases {
        let trace = router.route_hierarchical_with_trace(utterance, 3).unwrap();
        assert_eq!(trace.llm_tokens_used, 0);
        assert_eq!(
            trace.hops.len(),
            expected_hops,
            "unexpected hop count for {utterance:?}: {trace:?}"
        );
        assert_eq!(trace.hops[0].scope_node_id, None);
        if expected_hops == 2 {
            assert!(trace.hops[1].scope_node_id.is_some());
        }
        match trace.final_decision {
            RouteDecision::Matched { target_node_id, .. } => {
                assert_eq!(
                    target_node_id, expected_leaf,
                    "wrong leaf node for {utterance:?}: {trace:?}"
                );
            }
            other => panic!("expected match for {utterance:?}, got {other:?}"),
        }
    }

    // Sub-rule scope isolation: a GitHub query routed explicitly inside the Billing
    // scope must escape rather than leaking across scopes.
    assert_eq!(
        router
            .route_scoped(NODE_BILLING_ROOT, "merge approved pull request into main")
            .unwrap(),
        RouteDecision::EscapeHatch {
            reason: EscapeReason::BelowConfidenceThreshold,
        }
    );

    // Out-of-domain query must escalate at root without descending.
    let ood = router
        .route_hierarchical_with_trace("compose a baroque harpsichord fugue", 3)
        .unwrap();
    assert_eq!(ood.llm_tokens_used, 0);
    assert_eq!(ood.hops.len(), 1);
    assert_eq!(
        ood.final_decision,
        RouteDecision::EscapeHatch {
            reason: EscapeReason::BelowConfidenceThreshold,
        }
    );
}

#[test]
fn local_quantized_routing_stays_within_millisecond_budget_with_zero_llm_tokens() {
    let enc = FeatureEncoder::new(DEFAULT_VECTOR_DIM).unwrap();
    let mut entries = Vec::with_capacity(512);

    // Populate 256 root entries and 256 scoped sub-rule entries to simulate a
    // dense multi-skill compiled .taut bundle.
    for i in 0_u32..256 {
        let phrase = format!("skill domain {i} workflow automation handler task_{i}");
        let q = enc.encode_quantized(&phrase);
        entries.push(VectorEntry::new(1_000 + i, q.scale, 0.40, 1, q.values).unwrap());
    }
    for j in 0_u32..256 {
        let phrase = format!("subrule action {j} execute specialized operation step_{j}");
        let q = enc.encode_quantized(&phrase);
        entries.push(VectorEntry::scoped(1_042, 2_000 + j, q.scale, 0.40, 1, q.values).unwrap());
    }

    let index = VectorIndex::new(DEFAULT_VECTOR_DIM, entries).unwrap();
    let router = QuantizedRouter::new(&index).unwrap();

    // Warm up once, then measure 100 full hierarchical routes (text encode + int8 scan).
    let query = "skill domain 42 workflow automation handler task_42 subrule action 17 execute specialized operation step_17";
    let warmup = router.route_hierarchical_with_trace(query, 3).unwrap();
    assert_eq!(warmup.llm_tokens_used, 0);
    assert_eq!(warmup.hops.len(), 2);
    match warmup.final_decision {
        RouteDecision::Matched { target_node_id, .. } => assert_eq!(target_node_id, 2_017),
        other => panic!("expected hierarchical match to node 2017, got {other:?}"),
    }

    let iterations = 100_u32;
    let start = Instant::now();
    for _ in 0..iterations {
        let trace = router.route_hierarchical_with_trace(query, 3).unwrap();
        assert_eq!(trace.llm_tokens_used, 0);
        assert_eq!(trace.final_decision, warmup.final_decision);
    }
    let elapsed = start.elapsed();
    let avg_ms = (elapsed.as_secs_f64() * 1000.0) / f64::from(iterations);

    // Generous ceiling (10 ms/route even under unoptimized debug builds & CI load);
    // typical release/debug latency is sub-millisecond.
    assert!(
        avg_ms < 10.0,
        "average hierarchical local routing took {avg_ms:.3} ms (expected < 10.0 ms)"
    );
}
