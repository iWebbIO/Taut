use taut_format::{
    crc32, encode_container, BundleMetadata, EscapeAction, EscapePolicy, FormatError, GraphNode,
    SectionInput, SectionKind, ShardRecord, ShardTable, SideEffectClass, StateGraph, TautBundle,
    ToolRecord, ToolRegistry, Transition, TransitionCondition, TransitionTarget, VectorEntry,
    VectorIndex, FOOTER_SIZE, IDLE_CONTEXT_TOKENS,
};

fn build_sample_bundle() -> TautBundle {
    let metadata = BundleMetadata::new(
        "taut-reference-ops",
        "1.0.0",
        "tautc/0.1.0",
        0,
        vec!["billing.refund".to_owned(), "github.pr_review".to_owned()],
    )
    .unwrap();

    let shards = ShardTable::new(vec![
        ShardRecord::standard(
            100,
            46,
            "Extract order_id from user intent and call lookup_order. Write order_status register.",
        )
        .unwrap(),
        ShardRecord::standard(
            101,
            52,
            "Verify refund eligibility from order_status and invoke issue_refund when eligible.",
        )
        .unwrap(),
        ShardRecord::minimal_guard(102, 12, "Escalate immediately if policy check fails.").unwrap(),
    ])
    .unwrap();

    let tools = ToolRegistry::new(vec![
        ToolRecord::new(
            1,
            "lookup_order",
            br#"{"order_id":"string"}"#.to_vec(),
            SideEffectClass::ReadOnly,
        )
        .unwrap(),
        ToolRecord::new(
            2,
            "issue_refund",
            br#"{"order_id":"string","amount_cents":"u64"}"#.to_vec(),
            SideEffectClass::StateMutating,
        )
        .unwrap(),
        ToolRecord::new(
            3,
            "void_invoice",
            br#"{"invoice_id":"string"}"#.to_vec(),
            SideEffectClass::ExternalIrreversible,
        )
        .unwrap(),
    ])
    .unwrap();

    let vectors = VectorIndex::new(
        8,
        vec![
            VectorEntry::new(1, 0.0078, 0.80, 100, vec![120, -40, 15, 0, 64, -12, 8, 3]).unwrap(),
            VectorEntry::scoped(
                1,
                2,
                0.0156,
                0.85,
                90,
                vec![-128, 32, 96, -1, 0, 44, -8, 12],
            )
            .unwrap(),
        ],
    )
    .unwrap();

    let graph = StateGraph::new(vec![
        GraphNode {
            node_id: 1,
            shard_id: 100,
            tool_ids: vec![1],
            register_reads: vec!["user_prompt".to_owned()],
            register_writes: vec!["order_id".to_owned(), "order_status".to_owned()],
            transitions: vec![
                Transition {
                    priority: 1,
                    condition: TransitionCondition::ToolSuccess,
                    target: TransitionTarget::Node(2),
                },
                Transition {
                    priority: 2,
                    condition: TransitionCondition::ConfidenceBelow(0.65),
                    target: TransitionTarget::EscapeHatch,
                },
            ],
            escape_policy: EscapePolicy::new(1, 0.70, EscapeAction::FallbackNode(3)).unwrap(),
        },
        GraphNode {
            node_id: 2,
            shard_id: 101,
            tool_ids: vec![2, 3],
            register_reads: vec!["order_id".to_owned(), "order_status".to_owned()],
            register_writes: vec!["refund_receipt".to_owned()],
            transitions: vec![
                Transition {
                    priority: 1,
                    condition: TransitionCondition::MatchOutput("REFUNDED".to_owned()),
                    target: TransitionTarget::Terminal,
                },
                Transition {
                    priority: 2,
                    condition: TransitionCondition::ToolFailure,
                    target: TransitionTarget::Node(3),
                },
            ],
            escape_policy: EscapePolicy::new(2, 0.80, EscapeAction::EscalateToLlm).unwrap(),
        },
        GraphNode {
            node_id: 3,
            shard_id: 102,
            tool_ids: vec![],
            register_reads: vec!["order_status".to_owned()],
            register_writes: vec![],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::EscapeHatch,
            }],
            escape_policy: EscapePolicy::new(0, 0.90, EscapeAction::Abort).unwrap(),
        },
    ])
    .unwrap();

    TautBundle::new(metadata, 1, shards, tools, vectors, graph).unwrap()
}

#[test]
fn full_bundle_round_trip_is_byte_deterministic() {
    let bundle = build_sample_bundle();
    let bytes_a = bundle.encode().unwrap();
    let bytes_b = bundle.encode().unwrap();
    assert_eq!(bytes_a, bytes_b);

    let decoded = TautBundle::decode(&bytes_a).unwrap();
    assert_eq!(decoded, bundle);

    let summary = decoded.summary();
    assert_eq!(summary.bundle_name, "taut-reference-ops");
    assert_eq!(summary.skill_count, 2);
    assert_eq!(summary.vector_dim, 8);
    assert_eq!(summary.entry_node_id, 1);
    assert_eq!(summary.shard_count, 3);
    assert_eq!(summary.tool_count, 3);
    assert_eq!(summary.vector_count, 2);
    assert_eq!(summary.node_count, 3);
    assert_eq!(summary.max_shard_tokens, 52);
    assert_eq!(summary.max_tools_per_node, 2);
    assert_eq!(summary.idle_context_tokens, IDLE_CONTEXT_TOKENS);
}

#[test]
fn every_single_byte_corruption_in_bundle_is_rejected() {
    let encoded = build_sample_bundle().encode().unwrap();
    for idx in 0..encoded.len() {
        let mut corrupted = encoded.clone();
        corrupted[idx] ^= 0x01;
        assert!(
            TautBundle::decode(&corrupted).is_err(),
            "byte flip at offset {idx} was not detected"
        );
    }
}

#[test]
fn cross_section_referential_integrity_is_enforced() {
    let base = build_sample_bundle();

    // Missing entry_node_id
    assert_eq!(
        TautBundle::new(
            base.metadata().clone(),
            999,
            base.shards().clone(),
            base.tools().clone(),
            base.vectors().clone(),
            base.graph().clone(),
        ),
        Err(FormatError::MissingEntryNode(999))
    );

    // Unknown shard_id referenced by node
    let bad_shard_graph = StateGraph::new(vec![GraphNode {
        node_id: 1,
        shard_id: 777,
        tool_ids: vec![1],
        register_reads: vec![],
        register_writes: vec![],
        transitions: vec![],
        escape_policy: EscapePolicy::new(0, 0.5, EscapeAction::Abort).unwrap(),
    }])
    .unwrap();
    assert_eq!(
        TautBundle::new(
            base.metadata().clone(),
            1,
            base.shards().clone(),
            base.tools().clone(),
            VectorIndex::new(
                8,
                vec![VectorEntry::new(1, 0.1, 0.5, 1, vec![1; 8]).unwrap()]
            )
            .unwrap(),
            bad_shard_graph,
        ),
        Err(FormatError::UnknownShardReference {
            node_id: 1,
            shard_id: 777,
        })
    );

    // Unknown tool_id referenced by node
    let bad_tool_graph = StateGraph::new(vec![GraphNode {
        node_id: 1,
        shard_id: 100,
        tool_ids: vec![888],
        register_reads: vec![],
        register_writes: vec![],
        transitions: vec![],
        escape_policy: EscapePolicy::new(0, 0.5, EscapeAction::Abort).unwrap(),
    }])
    .unwrap();
    assert_eq!(
        TautBundle::new(
            base.metadata().clone(),
            1,
            base.shards().clone(),
            base.tools().clone(),
            VectorIndex::new(
                8,
                vec![VectorEntry::new(1, 0.1, 0.5, 1, vec![1; 8]).unwrap()]
            )
            .unwrap(),
            bad_tool_graph,
        ),
        Err(FormatError::UnknownToolReference {
            node_id: 1,
            tool_id: 888,
        })
    );

    // Unknown target_node_id in vector index
    assert_eq!(
        TautBundle::new(
            base.metadata().clone(),
            1,
            base.shards().clone(),
            base.tools().clone(),
            VectorIndex::new(
                8,
                vec![VectorEntry::new(404, 0.1, 0.5, 1, vec![1; 8]).unwrap()]
            )
            .unwrap(),
            base.graph().clone(),
        ),
        Err(FormatError::UnknownVectorTargetNode {
            target_node_id: 404,
        })
    );

    // Unknown scope_node_id in vector index
    assert_eq!(
        TautBundle::new(
            base.metadata().clone(),
            1,
            base.shards().clone(),
            base.tools().clone(),
            VectorIndex::new(
                8,
                vec![VectorEntry::scoped(505, 1, 0.1, 0.5, 1, vec![1; 8]).unwrap()]
            )
            .unwrap(),
            base.graph().clone(),
        ),
        Err(FormatError::UnknownVectorScopeNode { scope_node_id: 505 })
    );
}

#[test]
fn decode_rejects_missing_section_and_header_dim_mismatch() {
    let bundle = build_sample_bundle();
    let meta_bytes = bundle.metadata().encode().unwrap();
    let shard_bytes = bundle.shards().encode().unwrap();
    let tool_bytes = bundle.tools().encode().unwrap();
    let vector_bytes = bundle.vectors().encode().unwrap();
    let graph_bytes = bundle.graph().encode().unwrap();

    // Missing Graph section
    let incomplete = encode_container(
        8,
        1,
        &[
            SectionInput {
                kind: SectionKind::Metadata,
                item_count: 2,
                payload: &meta_bytes,
            },
            SectionInput {
                kind: SectionKind::Shards,
                item_count: 3,
                payload: &shard_bytes,
            },
            SectionInput {
                kind: SectionKind::Tools,
                item_count: 3,
                payload: &tool_bytes,
            },
            SectionInput {
                kind: SectionKind::Vectors,
                item_count: 2,
                payload: &vector_bytes,
            },
        ],
    )
    .unwrap();
    assert_eq!(
        TautBundle::decode(&incomplete),
        Err(FormatError::MissingSection(SectionKind::Graph))
    );

    // Header vector_dim != VectorIndex vector_dim (with re-signed whole-file CRC32)
    let mut dim_mismatch = encode_container(
        16,
        1,
        &[
            SectionInput {
                kind: SectionKind::Metadata,
                item_count: 2,
                payload: &meta_bytes,
            },
            SectionInput {
                kind: SectionKind::Shards,
                item_count: 3,
                payload: &shard_bytes,
            },
            SectionInput {
                kind: SectionKind::Tools,
                item_count: 3,
                payload: &tool_bytes,
            },
            SectionInput {
                kind: SectionKind::Vectors,
                item_count: 2,
                payload: &vector_bytes,
            },
            SectionInput {
                kind: SectionKind::Graph,
                item_count: 3,
                payload: &graph_bytes,
            },
        ],
    )
    .unwrap();
    // Sanity-check CRC is valid before decode
    let body_len = dim_mismatch.len() - FOOTER_SIZE;
    let crc = crc32(&dim_mismatch[..body_len]);
    dim_mismatch[body_len..].copy_from_slice(&crc.to_le_bytes());

    assert_eq!(
        TautBundle::decode(&dim_mismatch),
        Err(FormatError::HeaderVectorDimMismatch {
            header_dim: 16,
            index_dim: 8,
        })
    );
}
