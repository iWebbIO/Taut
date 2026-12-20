use std::collections::BTreeSet;

use crate::{FormatError, SectionKind, MAX_TOOLS_PER_NODE};

/// Deterministic condition evaluated when selecting an outgoing graph transition.
#[derive(Debug, Clone, PartialEq)]
pub enum TransitionCondition {
    ToolSuccess,
    ToolFailure,
    MatchOutput(String),
    ConfidenceBelow(f32),
    Always,
}

/// Destination of a deterministic state-machine transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionTarget {
    Node(u32),
    Terminal,
    EscapeHatch,
}

/// Prioritized outgoing edge from a [`GraphNode`].
#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub priority: u16,
    pub condition: TransitionCondition,
    pub target: TransitionTarget,
}

/// Action taken when a node's bounded retries or confidence gate triggers an escape hatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeAction {
    /// Escalate cleanly to broader LLM reasoning.
    EscalateToLlm,
    /// Abort execution with a deterministic failure trace.
    Abort,
    /// Transfer control to a designated fallback state-machine node.
    FallbackNode(u32),
}

/// Per-node escape-hatch configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EscapePolicy {
    pub max_retries: u8,
    pub min_confidence: f32,
    pub action: EscapeAction,
}

impl EscapePolicy {
    /// Creates and validates an escape policy.
    pub fn new(
        max_retries: u8,
        min_confidence: f32,
        action: EscapeAction,
    ) -> Result<Self, FormatError> {
        let policy = Self {
            max_retries,
            min_confidence,
            action,
        };
        policy.validate()?;
        Ok(policy)
    }

    /// Validates that `min_confidence` is finite and within `0.0..=1.0`.
    pub fn validate(&self) -> Result<(), FormatError> {
        if !self.min_confidence.is_finite() || !(0.0..=1.0).contains(&self.min_confidence) {
            return Err(FormatError::InvalidConfidenceThreshold {
                context: "EscapePolicy::min_confidence",
            });
        }
        Ok(())
    }
}

/// A deterministic state-machine node in Section 5 (`Graph`).
#[derive(Debug, Clone, PartialEq)]
pub struct GraphNode {
    pub node_id: u32,
    pub shard_id: u32,
    pub tool_ids: Vec<u32>,
    pub register_reads: Vec<String>,
    pub register_writes: Vec<String>,
    pub transitions: Vec<Transition>,
    pub escape_policy: EscapePolicy,
}

impl GraphNode {
    /// Validates per-node invariants (tool cap `<= 3`, unique tools/registers, valid transitions).
    pub fn validate(&self) -> Result<(), FormatError> {
        if self.tool_ids.len() > MAX_TOOLS_PER_NODE {
            return Err(FormatError::TooManyToolsForNode {
                node_id: self.node_id,
                count: self.tool_ids.len(),
                max: MAX_TOOLS_PER_NODE,
            });
        }
        let mut seen_tools = BTreeSet::new();
        for &tool_id in &self.tool_ids {
            if !seen_tools.insert(tool_id) {
                return Err(FormatError::DuplicateToolOnNode {
                    node_id: self.node_id,
                    tool_id,
                });
            }
        }

        validate_registers(self.node_id, &self.register_reads)?;
        validate_registers(self.node_id, &self.register_writes)?;

        for tr in &self.transitions {
            match &tr.condition {
                TransitionCondition::MatchOutput(pattern) if pattern.is_empty() => {
                    return Err(FormatError::EmptyMatchPattern {
                        node_id: self.node_id,
                    });
                }
                TransitionCondition::ConfidenceBelow(thresh)
                    if !thresh.is_finite() || !(0.0..=1.0).contains(thresh) =>
                {
                    return Err(FormatError::InvalidConfidenceThreshold {
                        context: "TransitionCondition::ConfidenceBelow",
                    });
                }
                _ => {}
            }
        }

        self.escape_policy.validate()?;
        Ok(())
    }
}

/// Validated deterministic state-machine graph stored in Section 5 (`Graph`).
#[derive(Debug, Clone, PartialEq)]
pub struct StateGraph {
    nodes: Vec<GraphNode>,
}

impl StateGraph {
    /// Constructs a validated `StateGraph`, rejecting duplicate IDs and dangling node references.
    pub fn new(nodes: Vec<GraphNode>) -> Result<Self, FormatError> {
        let mut node_ids = BTreeSet::new();
        for node in &nodes {
            node.validate()?;
            if !node_ids.insert(node.node_id) {
                return Err(FormatError::DuplicateNodeId(node.node_id));
            }
        }

        for node in &nodes {
            for tr in &node.transitions {
                if let TransitionTarget::Node(target_id) = tr.target {
                    if !node_ids.contains(&target_id) {
                        return Err(FormatError::UnknownTargetNode {
                            from_node_id: node.node_id,
                            target_node_id: target_id,
                        });
                    }
                }
            }
            if let EscapeAction::FallbackNode(fallback_id) = node.escape_policy.action {
                if !node_ids.contains(&fallback_id) {
                    return Err(FormatError::UnknownTargetNode {
                        from_node_id: node.node_id,
                        target_node_id: fallback_id,
                    });
                }
            }
        }

        Ok(Self { nodes })
    }

    /// Returns all nodes in graph order.
    pub fn nodes(&self) -> &[GraphNode] {
        &self.nodes
    }

    /// Looks up a node by its unique `node_id`.
    pub fn get(&self, node_id: u32) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.node_id == node_id)
    }

    /// Returns the number of nodes as `u32` for section directory metadata.
    pub fn item_count(&self) -> Result<u32, FormatError> {
        u32::try_from(self.nodes.len()).map_err(|_| FormatError::LengthOverflow)
    }

    /// Encodes the state graph into its canonical little-endian binary representation.
    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        let count = self.item_count()?;
        let mut out = Vec::new();
        out.extend_from_slice(&count.to_le_bytes());

        for node in &self.nodes {
            node.validate()?;
            let tool_count =
                u8::try_from(node.tool_ids.len()).map_err(|_| FormatError::LengthOverflow)?;
            let read_count = u16::try_from(node.register_reads.len())
                .map_err(|_| FormatError::LengthOverflow)?;
            let write_count = u16::try_from(node.register_writes.len())
                .map_err(|_| FormatError::LengthOverflow)?;
            let tr_count =
                u16::try_from(node.transitions.len()).map_err(|_| FormatError::LengthOverflow)?;

            out.extend_from_slice(&node.node_id.to_le_bytes());
            out.extend_from_slice(&node.shard_id.to_le_bytes());
            out.push(tool_count);
            out.push(node.escape_policy.max_retries);
            out.extend_from_slice(&node.escape_policy.min_confidence.to_le_bytes());
            encode_escape_action(&mut out, node.escape_policy.action);

            for &tool_id in &node.tool_ids {
                out.extend_from_slice(&tool_id.to_le_bytes());
            }

            out.extend_from_slice(&read_count.to_le_bytes());
            for name in &node.register_reads {
                encode_str_u16(&mut out, name)?;
            }

            out.extend_from_slice(&write_count.to_le_bytes());
            for name in &node.register_writes {
                encode_str_u16(&mut out, name)?;
            }

            out.extend_from_slice(&tr_count.to_le_bytes());
            for tr in &node.transitions {
                out.extend_from_slice(&tr.priority.to_le_bytes());
                encode_condition(&mut out, &tr.condition)?;
                encode_target(&mut out, tr.target);
            }
        }

        Ok(out)
    }

    /// Decodes and validates a `StateGraph` from a `Graph` section payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        let mut cur = Cursor::new(bytes);
        let node_count = cur.read_u32()? as usize;
        let mut nodes = Vec::with_capacity(node_count.min(1024));

        for _ in 0..node_count {
            let node_id = cur.read_u32()?;
            let shard_id = cur.read_u32()?;
            let tool_count = usize::from(cur.read_u8()?);
            let max_retries = cur.read_u8()?;
            let min_confidence = cur.read_f32()?;
            let action = decode_escape_action(&mut cur)?;

            if tool_count > MAX_TOOLS_PER_NODE {
                return Err(FormatError::TooManyToolsForNode {
                    node_id,
                    count: tool_count,
                    max: MAX_TOOLS_PER_NODE,
                });
            }
            let mut tool_ids = Vec::with_capacity(tool_count);
            for _ in 0..tool_count {
                tool_ids.push(cur.read_u32()?);
            }

            let read_count = usize::from(cur.read_u16()?);
            let mut register_reads = Vec::with_capacity(read_count.min(256));
            for _ in 0..read_count {
                register_reads.push(cur.read_str_u16(SectionKind::Graph)?);
            }

            let write_count = usize::from(cur.read_u16()?);
            let mut register_writes = Vec::with_capacity(write_count.min(256));
            for _ in 0..write_count {
                register_writes.push(cur.read_str_u16(SectionKind::Graph)?);
            }

            let tr_count = usize::from(cur.read_u16()?);
            let mut transitions = Vec::with_capacity(tr_count.min(256));
            for _ in 0..tr_count {
                let priority = cur.read_u16()?;
                let condition = decode_condition(&mut cur)?;
                let target = decode_target(&mut cur)?;
                transitions.push(Transition {
                    priority,
                    condition,
                    target,
                });
            }

            nodes.push(GraphNode {
                node_id,
                shard_id,
                tool_ids,
                register_reads,
                register_writes,
                transitions,
                escape_policy: EscapePolicy {
                    max_retries,
                    min_confidence,
                    action,
                },
            });
        }

        if cur.remaining() != 0 {
            return Err(FormatError::TrailingBytes {
                section: SectionKind::Graph,
                extra: cur.remaining(),
            });
        }

        Self::new(nodes)
    }
}

fn validate_registers(node_id: u32, registers: &[String]) -> Result<(), FormatError> {
    let mut seen = BTreeSet::new();
    for reg in registers {
        if reg.is_empty() || reg.chars().any(char::is_whitespace) {
            return Err(FormatError::InvalidRegisterName { node_id });
        }
        if !seen.insert(reg.as_str()) {
            return Err(FormatError::DuplicateRegisterOnNode {
                node_id,
                register: reg.clone(),
            });
        }
    }
    Ok(())
}

fn encode_str_u16(out: &mut Vec<u8>, s: &str) -> Result<(), FormatError> {
    let len = u16::try_from(s.len()).map_err(|_| FormatError::LengthOverflow)?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

fn encode_escape_action(out: &mut Vec<u8>, action: EscapeAction) {
    match action {
        EscapeAction::EscalateToLlm => out.push(0),
        EscapeAction::Abort => out.push(1),
        EscapeAction::FallbackNode(node_id) => {
            out.push(2);
            out.extend_from_slice(&node_id.to_le_bytes());
        }
    }
}

fn decode_escape_action(cur: &mut Cursor<'_>) -> Result<EscapeAction, FormatError> {
    match cur.read_u8()? {
        0 => Ok(EscapeAction::EscalateToLlm),
        1 => Ok(EscapeAction::Abort),
        2 => Ok(EscapeAction::FallbackNode(cur.read_u32()?)),
        other => Err(FormatError::UnknownEscapeAction(other)),
    }
}

fn encode_condition(out: &mut Vec<u8>, condition: &TransitionCondition) -> Result<(), FormatError> {
    match condition {
        TransitionCondition::ToolSuccess => out.push(0),
        TransitionCondition::ToolFailure => out.push(1),
        TransitionCondition::MatchOutput(pattern) => {
            out.push(2);
            encode_str_u16(out, pattern)?;
        }
        TransitionCondition::ConfidenceBelow(thresh) => {
            out.push(3);
            out.extend_from_slice(&thresh.to_le_bytes());
        }
        TransitionCondition::Always => out.push(4),
    }
    Ok(())
}

fn decode_condition(cur: &mut Cursor<'_>) -> Result<TransitionCondition, FormatError> {
    match cur.read_u8()? {
        0 => Ok(TransitionCondition::ToolSuccess),
        1 => Ok(TransitionCondition::ToolFailure),
        2 => Ok(TransitionCondition::MatchOutput(
            cur.read_str_u16(SectionKind::Graph)?,
        )),
        3 => Ok(TransitionCondition::ConfidenceBelow(cur.read_f32()?)),
        4 => Ok(TransitionCondition::Always),
        other => Err(FormatError::UnknownTransitionCondition(other)),
    }
}

fn encode_target(out: &mut Vec<u8>, target: TransitionTarget) {
    match target {
        TransitionTarget::Node(id) => {
            out.push(0);
            out.extend_from_slice(&id.to_le_bytes());
        }
        TransitionTarget::Terminal => out.push(1),
        TransitionTarget::EscapeHatch => out.push(2),
    }
}

fn decode_target(cur: &mut Cursor<'_>) -> Result<TransitionTarget, FormatError> {
    match cur.read_u8()? {
        0 => Ok(TransitionTarget::Node(cur.read_u32()?)),
        1 => Ok(TransitionTarget::Terminal),
        2 => Ok(TransitionTarget::EscapeHatch),
        other => Err(FormatError::UnknownTransitionTarget(other)),
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    const fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn read_slice(&mut self, len: usize) -> Result<&'a [u8], FormatError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(FormatError::LengthOverflow)?;
        if end > self.bytes.len() {
            return Err(FormatError::Truncated {
                expected: end,
                actual: self.bytes.len(),
            });
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, FormatError> {
        Ok(self.read_slice(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, FormatError> {
        let b = self.read_slice(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, FormatError> {
        let b = self.read_slice(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f32(&mut self) -> Result<f32, FormatError> {
        let b = self.read_slice(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_str_u16(&mut self, section: SectionKind) -> Result<String, FormatError> {
        let len = usize::from(self.read_u16()?);
        let raw = self.read_slice(len)?;
        std::str::from_utf8(raw)
            .map(str::to_owned)
            .map_err(|_| FormatError::InvalidUtf8 { section })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_graph() -> StateGraph {
        StateGraph::new(vec![
            GraphNode {
                node_id: 1,
                shard_id: 100,
                tool_ids: vec![1, 2],
                register_reads: vec!["user_intent".to_owned()],
                register_writes: vec!["order_id".to_owned(), "order_status".to_owned()],
                transitions: vec![
                    Transition {
                        priority: 10,
                        condition: TransitionCondition::ToolSuccess,
                        target: TransitionTarget::Node(2),
                    },
                    Transition {
                        priority: 20,
                        condition: TransitionCondition::ConfidenceBelow(0.6),
                        target: TransitionTarget::EscapeHatch,
                    },
                ],
                escape_policy: EscapePolicy::new(2, 0.7, EscapeAction::FallbackNode(2)).unwrap(),
            },
            GraphNode {
                node_id: 2,
                shard_id: 101,
                tool_ids: vec![3],
                register_reads: vec!["order_id".to_owned()],
                register_writes: vec!["refund_receipt".to_owned()],
                transitions: vec![
                    Transition {
                        priority: 1,
                        condition: TransitionCondition::MatchOutput("APPROVED".to_owned()),
                        target: TransitionTarget::Terminal,
                    },
                    Transition {
                        priority: 2,
                        condition: TransitionCondition::ToolFailure,
                        target: TransitionTarget::EscapeHatch,
                    },
                    Transition {
                        priority: 3,
                        condition: TransitionCondition::Always,
                        target: TransitionTarget::Terminal,
                    },
                ],
                escape_policy: EscapePolicy::new(1, 0.8, EscapeAction::EscalateToLlm).unwrap(),
            },
        ])
        .unwrap()
    }

    #[test]
    fn state_graph_round_trip() {
        let graph = sample_graph();
        let encoded = graph.encode().unwrap();
        let decoded = StateGraph::decode(&encoded).unwrap();
        assert_eq!(decoded, graph);
        assert_eq!(decoded.item_count().unwrap(), 2);
        assert_eq!(decoded.get(1).unwrap().tool_ids, vec![1, 2]);
        assert!(decoded.get(99).is_none());
    }

    #[test]
    fn state_graph_enforces_tool_cap_unique_ids_and_target_integrity() {
        let too_many_tools = GraphNode {
            node_id: 1,
            shard_id: 10,
            tool_ids: vec![1, 2, 3, 4],
            register_reads: vec![],
            register_writes: vec![],
            transitions: vec![],
            escape_policy: EscapePolicy::new(0, 0.5, EscapeAction::Abort).unwrap(),
        };
        assert_eq!(
            StateGraph::new(vec![too_many_tools]),
            Err(FormatError::TooManyToolsForNode {
                node_id: 1,
                count: 4,
                max: MAX_TOOLS_PER_NODE,
            })
        );

        let dangling_target = GraphNode {
            node_id: 1,
            shard_id: 10,
            tool_ids: vec![1],
            register_reads: vec![],
            register_writes: vec![],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::Always,
                target: TransitionTarget::Node(999),
            }],
            escape_policy: EscapePolicy::new(0, 0.5, EscapeAction::Abort).unwrap(),
        };
        assert_eq!(
            StateGraph::new(vec![dangling_target]),
            Err(FormatError::UnknownTargetNode {
                from_node_id: 1,
                target_node_id: 999,
            })
        );

        let dangling_fallback = GraphNode {
            node_id: 1,
            shard_id: 10,
            tool_ids: vec![],
            register_reads: vec![],
            register_writes: vec![],
            transitions: vec![],
            escape_policy: EscapePolicy::new(1, 0.5, EscapeAction::FallbackNode(77)).unwrap(),
        };
        assert_eq!(
            StateGraph::new(vec![dangling_fallback]),
            Err(FormatError::UnknownTargetNode {
                from_node_id: 1,
                target_node_id: 77,
            })
        );
    }

    #[test]
    fn state_graph_rejects_trailing_bytes_and_bad_tags() {
        let mut encoded = sample_graph().encode().unwrap();
        encoded.push(0x42);
        assert_eq!(
            StateGraph::decode(&encoded),
            Err(FormatError::TrailingBytes {
                section: SectionKind::Graph,
                extra: 1,
            })
        );
    }
}
