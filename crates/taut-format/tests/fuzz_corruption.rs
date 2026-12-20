#![forbid(unsafe_code)]
#![deny(warnings)]

use taut_format::{
    crc32, BundleContainer, BundleMetadata, EscapeAction, EscapePolicy, GraphNode, ShardRecord,
    ShardTable, SideEffectClass, StateGraph, TautBundle, ToolRecord, ToolRegistry, Transition,
    TransitionCondition, TransitionTarget, VectorEntry, VectorIndex, FORMAT_VERSION_MAJOR,
    FORMAT_VERSION_MINOR, MAGIC,
};

struct Rng64(u64);

impl Rng64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn next_u8(&mut self) -> u8 {
        (self.next_u64() & 0xFF) as u8
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        (self.next_u64() as usize) % bound
    }
}

fn build_valid_bundle(vector_dim: u16) -> TautBundle {
    let metadata = BundleMetadata::new(
        "fuzz-bundle",
        "0.2.0",
        "0.1.0",
        0,
        vec!["skill_a".to_string()],
    )
    .expect("metadata");
    let shards = ShardTable::new(vec![
        ShardRecord::standard(
            1,
            34,
            "Inspect system state concisely using the scoped read tool and extract only the declared status register.",
        )
        .expect("shard 1"),
        ShardRecord::minimal_guard(2, 8, "Minimal guard fallback shard.").expect("shard 2"),
    ])
    .expect("shards");
    let tools = ToolRegistry::new(vec![ToolRecord::new(
        1,
        "ops::read_state",
        br#"{"type":"object"}"#.to_vec(),
        SideEffectClass::ReadOnly,
    )
    .expect("tool 1")])
    .expect("tools");
    let mut vec_vals = vec![0_i8; usize::from(vector_dim)];
    if !vec_vals.is_empty() {
        vec_vals[0] = 127;
    }
    let vectors = VectorIndex::new(
        vector_dim,
        vec![VectorEntry::new(1, 1.0 / 127.0, 0.50, 10, vec_vals).expect("vec 1")],
    )
    .expect("vectors");
    let graph = StateGraph::new(vec![
        GraphNode {
            node_id: 1,
            shard_id: 1,
            tool_ids: vec![1],
            register_reads: vec![],
            register_writes: vec!["status".to_string()],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::ToolSuccess,
                target: TransitionTarget::Node(2),
            }],
            escape_policy: EscapePolicy::new(1, 0.65, EscapeAction::FallbackNode(2))
                .expect("policy 1"),
        },
        GraphNode {
            node_id: 2,
            shard_id: 2,
            tool_ids: vec![],
            register_reads: vec!["status".to_string()],
            register_writes: vec![],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(0, 0.50, EscapeAction::Abort).expect("policy 2"),
        },
    ])
    .expect("graph");

    TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("bundle")
}

#[test]
fn every_prefix_truncation_of_valid_bundle_fails_cleanly_without_panic() {
    let encoded = build_valid_bundle(32).encode().expect("encode");
    assert!(encoded.len() > 100);

    for len in 0..encoded.len() {
        let truncated = &encoded[..len];
        assert!(
            TautBundle::decode(truncated).is_err(),
            "truncated bundle of length {len} must not decode"
        );
    }

    // Trailing garbage byte must also be rejected cleanly.
    let mut with_trailing = encoded.clone();
    with_trailing.push(0x00);
    assert!(TautBundle::decode(&with_trailing).is_err());
}

#[test]
fn deterministic_random_binary_corpus_never_panics_in_decoders() {
    let mut rng = Rng64::new(0x5EED_FA57_C0DE_1234);

    for case in 0..500 {
        let len = rng.next_usize(384);
        let mut buf = vec![0_u8; len];
        for byte in &mut buf {
            *byte = rng.next_u8();
        }

        // Half the corpus stamps a valid TAUT v1.0 header + valid trailing file CRC32
        // to exercise deep directory and section-payload parsing paths.
        if case % 2 == 0 && buf.len() >= 36 {
            buf[0..4].copy_from_slice(&MAGIC);
            buf[4..6].copy_from_slice(&FORMAT_VERSION_MAJOR.to_le_bytes());
            buf[6..8].copy_from_slice(&FORMAT_VERSION_MINOR.to_le_bytes());
            buf[8..12].copy_from_slice(&0_u32.to_le_bytes()); // flags = 0
            buf[24..32].copy_from_slice(&[0_u8; 8]); // reserved = 0
            let payload_len = buf.len() - 4;
            let crc = crc32(&buf[..payload_len]);
            buf[payload_len..].copy_from_slice(&crc.to_le_bytes());
        }

        // None of these decoders may panic on arbitrary or adversarial bytes.
        let _ = TautBundle::decode(&buf);
        let _ = BundleContainer::parse(&buf);
        let _ = BundleMetadata::decode(&buf);
        let _ = ShardTable::decode(&buf);
        let _ = ToolRegistry::decode(&buf);
        let _ = VectorIndex::decode(&buf);
        let _ = StateGraph::decode(&buf);
    }
}

#[test]
fn resigned_section_payload_mutations_are_caught_by_section_crc() {
    let encoded = build_valid_bundle(16).encode().expect("encode");
    // Header (32) + 5 directory entries (5 * 24 = 120) = 152 bytes before section payloads.
    let payload_start = 32 + 5 * 24;
    let payload_end = encoded.len() - 4;
    assert!(payload_end > payload_start);

    for offset in (payload_start..payload_end).step_by(7) {
        let mut mutated = encoded.clone();
        mutated[offset] ^= 0x5A;
        // Re-sign ONLY the trailing whole-file CRC32 to prove per-section CRC32 catches tampering.
        let new_file_crc = crc32(&mutated[..payload_end]);
        mutated[payload_end..].copy_from_slice(&new_file_crc.to_le_bytes());
        assert!(
            TautBundle::decode(&mutated).is_err(),
            "mutated section byte at offset {offset} with re-signed file CRC must still fail"
        );
    }
}

#[test]
fn boundary_vector_dimensions_round_trip_and_reject_invalid_values() {
    for dim in [1_u16, 16, 64, 128, 256, 512] {
        let bundle = build_valid_bundle(dim);
        let bytes = bundle.encode().expect("encode boundary dim");
        let decoded = TautBundle::decode(&bytes).expect("decode boundary dim");
        assert_eq!(decoded.vectors().vector_dim(), dim);
        assert_eq!(decoded, bundle);
    }

    // Zero vector dimension must be rejected.
    assert!(VectorIndex::new(0, vec![]).is_err());

    // Non-finite scale and out-of-range confidence must be rejected.
    assert!(VectorEntry::new(1, f32::NAN, 0.5, 1, vec![127]).is_err());
    assert!(VectorEntry::new(1, f32::INFINITY, 0.5, 1, vec![127]).is_err());
    assert!(VectorEntry::new(1, 0.0, 0.5, 1, vec![127]).is_err());
    assert!(VectorEntry::new(1, 0.01, 1.5, 1, vec![127]).is_err());
    assert!(VectorEntry::new(1, 0.01, -0.1, 1, vec![127]).is_err());
}
