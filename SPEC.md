# Taut Technical Specification (v0.1)

Taut is a compiled single-file skill format (`.taut`) and a runtime-first agent harness designed to eliminate `SKILL.md` prompt bloat and idle MCP tool-schema context pollution.

## 1. Core Architectural Invariants

Every component in Taut must uphold these non-negotiable invariants:

1. **Zero Idle Context Overhead**: Installed skills and tool definitions consume **0 LLM context tokens** while idle. No raw `SKILL.md` files or full MCP JSON tool catalogs are ever injected into the system prompt up front.
2. **Harness-as-CPU, LLM-as-Co-Processor**: The Taut runtime harness owns control flow, state transitions, tool dispatch, and context memory. The LLM is invoked as a stateless co-processor only for bounded reasoning steps inside an active node.
3. **Zero-Token Local Routing**: User intents and sub-rules are routed locally in milliseconds using pre-computed `int8` quantized routing vectors embedded inside the `.taut` bundle, incurring zero LLM calls and zero prompt tokens.
4. **Just-In-Time Micro-Prompt Shards**: On entering a state node, the harness injects only the active node's micro-prompt shard (**30–80 tokens**) and its **1–3 valid scoped tool schemas**.
5. **Immediate Dynamic Pruning**: Intermediate tool outputs and transient reasoning traces are pruned immediately upon state transition; only explicitly declared typed state registers carry forward to the next node.
6. **Deterministic Control Flow + Explicit Escape Hatch**: Normal execution follows a compiled deterministic state graph. When local routing confidence falls below threshold or a node encounters an unrecoverable tool/validation error, the harness triggers an explicit, bounded **escape hatch** to broader LLM reasoning.
7. **Compile-Time Graph & Vector Merging**: Adding or updating skills mutates and merges the compiled state graph and routing vector index at compile time—detecting and resolving trigger collisions before runtime rather than stacking conflicting prose files.

---

## 2. Compiled Single-File Bundle Format (`.taut` v1)

A `.taut` artifact is a self-contained, little-endian binary file suitable for memory-mapped or sequential zero-copy loading.

### 2.1 File Layout

```text
+--------------------------------------------------+
| Fixed Header (32 bytes)                          |
+--------------------------------------------------+
| Section Directory (N * 24 bytes)                 |
+--------------------------------------------------+
| Section 0: Metadata & Provenance                 |
| Section 1: Micro-Prompt Shard Table              |
| Section 2: Scoped Tool Schema Registry           |
| Section 3: Quantized Routing Vector Index (int8) |
| Section 4: Deterministic State-Machine Graph     |
+--------------------------------------------------+
| Trailing Integrity Footer (CRC32, 4 bytes)       |
+--------------------------------------------------+
```

### 2.2 Fixed Header (32 bytes, little-endian)

| Offset | Size | Field | Description |
| --- | --- | --- | --- |
| `0x00` | 4 | `magic` | ASCII bytes `TAUT` (`0x54 0x41 0x55 0x54`) |
| `0x04` | 2 | `version_major` | Major format version (`1`) |
| `0x06` | 2 | `version_minor` | Minor format version (`0`) |
| `0x08` | 4 | `flags` | Bitfield (reserved; must be `0` in v1.0) |
| `0x0C` | 2 | `section_count` | Number of entries in the section directory |
| `0x0E` | 2 | `vector_dim` | Dimension of quantized routing vectors (e.g., `128` or `256`) |
| `0x10` | 4 | `entry_node_id` | Default root/router entry node ID |
| `0x14` | 4 | `payload_size` | Total byte length of directory + all sections |
| `0x18` | 8 | `reserved` | Zero-filled reserved bytes for future alignment |

### 2.3 Section Directory Entry (24 bytes, little-endian)

| Offset | Size | Field | Description |
| --- | --- | --- | --- |
| `0x00` | 2 | `section_kind` | `1=Metadata`, `2=Shards`, `3=Tools`, `4=Vectors`, `5=Graph` |
| `0x02` | 2 | `section_flags` | Reserved (`0`) |
| `0x04` | 4 | `offset` | Byte offset from start of file |
| `0x08` | 4 | `length` | Byte length of section payload |
| `0x0C` | 4 | `item_count` | Number of records inside the section |
| `0x10` | 4 | `crc32` | IEEE CRC32 checksum of the section payload |
| `0x14` | 4 | `reserved` | Zero-filled (`0`) |

### 2.4 Section Contracts

- **Micro-Prompt Shard Table (`Shards`)**: Indexed UTF-8 prompt fragments. Each shard records its `shard_id`, pre-validated `token_count` (compiler rejects shards outside the `30–80` token budget unless explicitly marked as a minimal guard shard), and UTF-8 bytes.
- **Scoped Tool Schema Registry (`Tools`)**: Compact canonical tool definitions (`tool_id`, `name`, `compact_schema_bytes`, `side_effect_class`). Nodes reference tools strictly by `tool_id` (1 to 3 tools per node).
- **Quantized Routing Vector Index (`Vectors`)**: Symmetric `int8` quantized unit vectors (`i8[vector_dim]`), per-vector `f32` scale factor, `target_node_id`, `min_confidence` threshold (`f32`), and `priority` tie-breaker.
- **Deterministic State-Machine Graph (`Graph`)**: Directed graph of `Node` records (`node_id`, `shard_id`, `tool_ids[0..3]`, `register_reads`, `register_writes`, `transitions[]`, `escape_policy`). Each transition defines a deterministic `TransitionCondition` (`ToolSuccess`, `ToolFailure`, `MatchOutput`, `ConfidenceBelow`, `Always`) and target `next_node_id` or `Terminal`.

### 2.5 Integrity & Compatibility

- Decoders **must** verify `magic`, `version_major`, bounds of every section offset/length, per-section CRC32, and the trailing whole-file CRC32 before exposing any records.
- Unknown `version_major` values or corrupted checksums must fail fast with a typed error.

---

## 3. Source Format & Compilation Pipeline

Skills are authored in declarative, human-readable manifests (`.taut.toml` / skill modules) and compiled into a single `.taut` bundle:

```text
skill sources (.taut.toml)
  -> [1. Parse]        Strict declarative schema parsing
  -> [2. Validate]     Token budget (30-80), tool count (1-3), reachability, cycle guards
  -> [3. Merge]        Graph node merging & trigger vector collision detection/resolution
  -> [4. Quantize]     Deterministic feature/embedding vectorization & int8 quantization
  -> [5. Emit]         Canonical little-endian .taut binary + CRC32 checksums
```

### 3.1 Compile-Time Collision Resolution

When merging two or more skills into one `.taut` bundle:
- **Node ID collisions**: Resolved via namespaced skill prefixes (`<skill_name>::<node_name>`) unless an explicit `merge_into` hook is declared.
- **Trigger vector collisions**: If two distinct target nodes have routing vectors with cosine similarity exceeding the configured collision threshold (default `0.92`) without an explicit disambiguation sub-rule or priority override, compilation **fails with a diagnostic** listing both triggers and their similarity score.

---

## 4. Runtime Harness Execution Loop

The runtime harness executes a single turn deterministically:

1. **Local Route (0 LLM tokens)**: Encode input locally, compute quantized dot-product/cosine similarity against the `Vectors` index, and select the highest-scoring `target_node_id`.
2. **Confidence Gate**: If `top_score < node.min_confidence` (or top-2 margin is ambiguous), enter the **Escape Hatch** directly rather than misfiring a deterministic graph.
3. **JIT Context Assembly**: Load only `node.shard_id` (30–80 tokens), `node.tool_ids` (1–3 tools), and the declared `register_reads` from state memory.
4. **Co-Processor Step**: Invoke the stateless `CoProcessor` trait with the minimal micro-prompt and scoped tools.
5. **Tool Execution & State Capture**: Execute any requested tool call (rejecting any tool ID not in `node.tool_ids`), extract declared `register_writes`, and **immediately prune** raw intermediate tool output from the prompt context.
6. **Deterministic Transition**: Evaluate `transitions[]` in priority order to advance to `next_node_id`, terminate cleanly, or invoke the **Escape Hatch** on bounded retry exhaustion or unexpected failure.

---

## 5. Implementation Standards

- **Core Implementation Language**: Rust (edition 2021+, zero external runtime dependencies in core library crates for deterministic offline builds, fast compilation, and minimal binary footprint).
- **Safety**: `#![forbid(unsafe_code)]` across all workspace crates.
- **Strictness**: Warnings are treated as errors (`-D warnings`) in both `rustc` and `clippy`.
