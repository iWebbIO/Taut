use taut_format::{
    crc32, BundleContainer, BundleMetadata, EscapeAction, EscapePolicy, FormatError, GraphNode,
    SectionKind, ShardRecord, ShardTable, SideEffectClass, StateGraph, TautBundle, ToolRecord,
    ToolRegistry, Transition, TransitionCondition, TransitionTarget, VectorEntry, VectorIndex,
    FOOTER_SIZE, FORMAT_VERSION_MAJOR, FORMAT_VERSION_MINOR, HEADER_SIZE, IDLE_CONTEXT_TOKENS,
    MAGIC, MAX_SHARD_TOKENS, MAX_TOOLS_PER_NODE, SECTION_ENTRY_SIZE,
};

const GOLDEN_V1_0_BYTES: &[u8] = include_bytes!("fixtures/conformance_v1_0.taut");

/// Builds the canonical v1.0 conformance bundle exercising every binary codec variant:
/// - Metadata: reproducible epoch (0), multiple skills
/// - Shards: standard micro-prompt + minimal-guard shard
/// - Tools: all 4 SideEffectClass variants
/// - Vectors: root-scoped + node-scoped hierarchical vectors
/// - Graph: all 5 TransitionCondition, all 3 TransitionTarget, and all 3 EscapeAction variants
fn canonical_conformance_bundle() -> TautBundle {
    let metadata = BundleMetadata::new(
        "taut-v1-conformance",
        "1.0.0",
        "0.9.0",
        0,
        vec!["alpha_ops".to_owned(), "beta_guard".to_owned()],
    )
    .expect("valid metadata");

    let shards = ShardTable::new(vec![
        ShardRecord::standard(
            1,
            36,
            "Inspect incoming telemetry using read_metrics and apply_patch, then store status_code cleanly in registers.",
        )
        .expect("shard 1"),
        ShardRecord::minimal_guard(2, 12, "Confirm guard invariant before finalizing.")
            .expect("shard 2"),
        ShardRecord::standard(
            3,
            34,
            "Execute irreversible dispatch_alert using verified status_code register and emit concise audit summary.",
        )
        .expect("shard 3"),
    ])
    .expect("valid shards");

    let tools = ToolRegistry::new(vec![
        ToolRecord::new(
            1,
            "read_metrics",
            r#"{"type":"object","properties":{"service":{"type":"string"}}}"#,
            SideEffectClass::ReadOnly,
        )
        .expect("tool 1"),
        ToolRecord::new(
            2,
            "put_checkpoint",
            r#"{"type":"object","properties":{"key":{"type":"string"}}}"#,
            SideEffectClass::IdempotentWrite,
        )
        .expect("tool 2"),
        ToolRecord::new(
            3,
            "apply_patch",
            r#"{"type":"object","properties":{"id":{"type":"string"}}}"#,
            SideEffectClass::StateMutating,
        )
        .expect("tool 3"),
        ToolRecord::new(
            4,
            "dispatch_alert",
            r#"{"type":"object","properties":{"severity":{"type":"string"}}}"#,
            SideEffectClass::ExternalIrreversible,
        )
        .expect("tool 4"),
    ])
    .expect("valid tools");

    let vectors = VectorIndex::new(
        8,
        vec![
            VectorEntry::new(1, 0.0125, 0.60, 10, vec![120, -40, 32, 0, -15, 64, 12, -8])
                .expect("root vector 1"),
            VectorEntry::scoped(1, 3, 0.015, 0.72, 20, vec![-30, 95, 18, 44, -60, 10, 5, 77])
                .expect("scoped vector 1->3"),
        ],
    )
    .expect("valid vectors");

    let graph = StateGraph::new(vec![
        GraphNode {
            node_id: 1,
            shard_id: 1,
            tool_ids: vec![1, 2, 3],
            register_reads: vec![],
            register_writes: vec!["status_code".to_owned()],
            transitions: vec![
                Transition {
                    priority: 1,
                    condition: TransitionCondition::ToolSuccess,
                    target: TransitionTarget::Node(2),
                },
                Transition {
                    priority: 2,
                    condition: TransitionCondition::ToolFailure,
                    target: TransitionTarget::EscapeHatch,
                },
                Transition {
                    priority: 3,
                    condition: TransitionCondition::ConfidenceBelow(0.55),
                    target: TransitionTarget::EscapeHatch,
                },
            ],
            escape_policy: EscapePolicy::new(2, 0.65, EscapeAction::FallbackNode(2))
                .expect("escape 1"),
        },
        GraphNode {
            node_id: 2,
            shard_id: 2,
            tool_ids: vec![],
            register_reads: vec!["status_code".to_owned()],
            register_writes: vec!["guard_ok".to_owned()],
            transitions: vec![
                Transition {
                    priority: 1,
                    condition: TransitionCondition::MatchOutput("ESCALATE".to_owned()),
                    target: TransitionTarget::Node(3),
                },
                Transition {
                    priority: 2,
                    condition: TransitionCondition::Always,
                    target: TransitionTarget::Terminal,
                },
            ],
            escape_policy: EscapePolicy::new(1, 0.70, EscapeAction::EscalateToLlm)
                .expect("escape 2"),
        },
        GraphNode {
            node_id: 3,
            shard_id: 3,
            tool_ids: vec![4],
            register_reads: vec!["status_code".to_owned(), "guard_ok".to_owned()],
            register_writes: vec!["alert_id".to_owned()],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(0, 0.80, EscapeAction::Abort).expect("escape 3"),
        },
    ])
    .expect("valid graph");

    TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("valid conformance bundle")
}

fn recompute_footer_crc32(bytes: &mut [u8]) {
    let body_len = bytes.len() - FOOTER_SIZE;
    let checksum = crc32(&bytes[..body_len]);
    bytes[body_len..].copy_from_slice(&checksum.to_le_bytes());
}

#[test]
fn golden_v1_0_fixture_matches_canonical_encoding_byte_for_byte() {
    let expected = canonical_conformance_bundle();
    let encoded = expected.encode().expect("encode conformance bundle");

    assert_eq!(
        GOLDEN_V1_0_BYTES,
        encoded.as_slice(),
        "v1.0 binary wire layout drifted from committed golden fixture"
    );

    // Verify fixed 32-byte header wire fields
    assert_eq!(&GOLDEN_V1_0_BYTES[0..4], &MAGIC);
    assert_eq!(
        u16::from_le_bytes([GOLDEN_V1_0_BYTES[4], GOLDEN_V1_0_BYTES[5]]),
        FORMAT_VERSION_MAJOR
    );
    assert_eq!(
        u16::from_le_bytes([GOLDEN_V1_0_BYTES[6], GOLDEN_V1_0_BYTES[7]]),
        FORMAT_VERSION_MINOR
    );
    assert_eq!(
        u32::from_le_bytes([
            GOLDEN_V1_0_BYTES[8],
            GOLDEN_V1_0_BYTES[9],
            GOLDEN_V1_0_BYTES[10],
            GOLDEN_V1_0_BYTES[11],
        ]),
        0
    );
    assert_eq!(
        u16::from_le_bytes([GOLDEN_V1_0_BYTES[12], GOLDEN_V1_0_BYTES[13]]),
        5
    );
    assert_eq!(
        u16::from_le_bytes([GOLDEN_V1_0_BYTES[14], GOLDEN_V1_0_BYTES[15]]),
        8
    );
    assert_eq!(
        u32::from_le_bytes([
            GOLDEN_V1_0_BYTES[16],
            GOLDEN_V1_0_BYTES[17],
            GOLDEN_V1_0_BYTES[18],
            GOLDEN_V1_0_BYTES[19],
        ]),
        1
    );
    assert_eq!(&GOLDEN_V1_0_BYTES[24..32], &[0u8; 8]);

    // Verify section directory ordering, contiguous offsets, and decode equality
    let container = BundleContainer::parse(GOLDEN_V1_0_BYTES).expect("decode container");
    assert_eq!(container.entries().len(), 5);
    let expected_kinds = [
        SectionKind::Metadata,
        SectionKind::Shards,
        SectionKind::Tools,
        SectionKind::Vectors,
        SectionKind::Graph,
    ];
    let mut expected_offset = (HEADER_SIZE + 5 * SECTION_ENTRY_SIZE) as u32;
    for (entry, &kind) in container.entries().iter().zip(expected_kinds.iter()) {
        assert_eq!(entry.kind, kind);
        assert_eq!(entry.flags, 0);
        assert_eq!(entry.offset, expected_offset);
        expected_offset += entry.length;
    }
    assert_eq!(
        expected_offset as usize + FOOTER_SIZE,
        GOLDEN_V1_0_BYTES.len()
    );

    let decoded = TautBundle::decode(GOLDEN_V1_0_BYTES).expect("decode golden bundle");
    assert_eq!(decoded, expected);

    let summary = decoded.summary();
    assert_eq!(summary.idle_context_tokens, IDLE_CONTEXT_TOKENS);
    assert!(summary.max_shard_tokens <= MAX_SHARD_TOKENS);
    assert!(summary.max_tools_per_node <= MAX_TOOLS_PER_NODE);
}

#[test]
fn v1_minor_version_forward_compatibility_decodes_cleanly() {
    let mut patched = GOLDEN_V1_0_BYTES.to_vec();
    patched[6..8].copy_from_slice(&1u16.to_le_bytes());
    recompute_footer_crc32(&mut patched);

    let container = BundleContainer::parse(&patched).expect("v1.1 container must decode");
    assert_eq!(container.header().version_major, 1);
    assert_eq!(container.header().version_minor, 1);

    let decoded = TautBundle::decode(&patched).expect("v1.1 bundle must decode");
    assert_eq!(decoded, canonical_conformance_bundle());
}

#[test]
fn v1_major_version_and_reserved_bits_rejection_matrix() {
    for bad_major in [0u16, 2u16, 99u16] {
        let mut patched = GOLDEN_V1_0_BYTES.to_vec();
        patched[4..6].copy_from_slice(&bad_major.to_le_bytes());
        recompute_footer_crc32(&mut patched);
        let err = TautBundle::decode(&patched).expect_err("unsupported major must fail");
        assert_eq!(
            err,
            FormatError::UnsupportedMajorVersion {
                found: bad_major,
                supported: FORMAT_VERSION_MAJOR,
            }
        );
    }

    // Non-zero header flags
    let mut bad_flags = GOLDEN_V1_0_BYTES.to_vec();
    bad_flags[8..12].copy_from_slice(&1u32.to_le_bytes());
    recompute_footer_crc32(&mut bad_flags);
    assert_eq!(
        TautBundle::decode(&bad_flags).expect_err("non-zero header flags must fail"),
        FormatError::NonZeroHeaderFlags(1)
    );

    // Non-zero header reserved bytes
    let mut bad_reserved = GOLDEN_V1_0_BYTES.to_vec();
    bad_reserved[31] = 0x01;
    recompute_footer_crc32(&mut bad_reserved);
    assert_eq!(
        TautBundle::decode(&bad_reserved).expect_err("non-zero reserved bytes must fail"),
        FormatError::NonZeroReservedBytes
    );
}

#[test]
fn v1_single_bit_flip_in_every_section_and_footer_is_detected() {
    let container = BundleContainer::parse(GOLDEN_V1_0_BYTES).expect("decode container");

    // Flip 1 bit in each of the 5 section payloads -> must trigger FileCrcMismatch
    for entry in container.entries() {
        let mut mutated = GOLDEN_V1_0_BYTES.to_vec();
        let target_byte = entry.offset as usize;
        mutated[target_byte] ^= 0x01;
        let err = TautBundle::decode(&mutated).expect_err("bit flip must fail");
        assert!(
            matches!(err, FormatError::FileChecksumMismatch { .. }),
            "expected FileChecksumMismatch for {:?}, got {err:?}",
            entry.kind
        );

        // Even if attacker recomputes the whole-file footer CRC, per-section CRC must catch it
        recompute_footer_crc32(&mut mutated);
        let err_sec = TautBundle::decode(&mutated).expect_err("section CRC must catch bit flip");
        assert!(
            matches!(err_sec, FormatError::SectionChecksumMismatch { kind, .. } if kind == entry.kind),
            "expected SectionChecksumMismatch for {:?}, got {err_sec:?}",
            entry.kind
        );
    }

    // Flip 1 bit in footer CRC32 itself
    let mut bad_footer = GOLDEN_V1_0_BYTES.to_vec();
    let last = bad_footer.len() - 1;
    bad_footer[last] ^= 0x80;
    assert!(matches!(
        TautBundle::decode(&bad_footer).expect_err("footer flip must fail"),
        FormatError::FileChecksumMismatch { .. }
    ));
}
