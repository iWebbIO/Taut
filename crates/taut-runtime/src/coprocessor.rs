use std::collections::{BTreeMap, VecDeque};

use taut_format::{SideEffectClass, ToolRecord};

use crate::{ContextAccounting, RegisterValue, RuntimeError};

/// Scoped tool view exposed to a single state node (1–3 tools max per node).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedTool {
    pub tool_id: u32,
    pub name: String,
    pub compact_schema: Vec<u8>,
    pub side_effect_class: SideEffectClass,
}

impl From<&ToolRecord> for ScopedTool {
    fn from(record: &ToolRecord) -> Self {
        Self {
            tool_id: record.tool_id,
            name: record.name.clone(),
            compact_schema: record.compact_schema.clone(),
            side_effect_class: record.side_effect_class,
        }
    }
}

/// Stateless input passed to [`CoProcessor::step`] for a single graph node activation.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeRequest {
    pub node_id: u32,
    pub user_input: String,
    pub shard_id: u32,
    pub shard_prompt: String,
    pub shard_token_count: u16,
    /// Complete JIT-assembled prompt (active shard + scoped tools + projected register reads).
    pub assembled_prompt: String,
    /// Token breakdown for this bounded node invocation.
    pub context_accounting: ContextAccounting,
    pub scoped_tools: Vec<ScopedTool>,
    pub registers: BTreeMap<String, RegisterValue>,
    pub attempt: u8,
}

/// Tool call emitted by a [`CoProcessor`] during a bounded node step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallRequest {
    pub tool_id: u32,
    pub arguments: String,
}

/// Output produced by a stateless [`CoProcessor`] invocation.
#[derive(Debug, Clone, PartialEq)]
pub struct CoProcessorResponse {
    pub output: String,
    pub confidence: f32,
    pub tool_call: Option<ToolCallRequest>,
    pub register_writes: BTreeMap<String, RegisterValue>,
}

impl CoProcessorResponse {
    /// Creates a simple text response with no tool call and full confidence (`1.0`).
    pub fn text(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
            confidence: 1.0,
            tool_call: None,
            register_writes: BTreeMap::new(),
        }
    }

    /// Sets the confidence score (`0.0..=1.0`).
    pub fn with_confidence(mut self, confidence: f32) -> Self {
        self.confidence = confidence;
        self
    }

    /// Attaches a scoped tool call request.
    pub fn with_tool_call(mut self, tool_id: u32, arguments: impl Into<String>) -> Self {
        self.tool_call = Some(ToolCallRequest {
            tool_id,
            arguments: arguments.into(),
        });
        self
    }

    /// Adds a register write to be committed if declared on the active node.
    pub fn with_register_write(
        mut self,
        name: impl Into<String>,
        value: impl Into<RegisterValue>,
    ) -> Self {
        self.register_writes.insert(name.into(), value.into());
        self
    }
}

/// Result returned by a [`ToolExecutor`] after executing a scoped tool.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolExecutionResult {
    pub tool_id: u32,
    pub success: bool,
    /// Raw intermediate tool output; pruned immediately after extracting registers.
    pub raw_output: String,
    /// Structured values extracted for declared `register_writes`.
    pub extracted_registers: BTreeMap<String, RegisterValue>,
}

impl ToolExecutionResult {
    /// Creates a successful tool execution result.
    pub fn success(tool_id: u32, raw_output: impl Into<String>) -> Self {
        Self {
            tool_id,
            success: true,
            raw_output: raw_output.into(),
            extracted_registers: BTreeMap::new(),
        }
    }

    /// Creates a failed tool execution result.
    pub fn failure(tool_id: u32, raw_output: impl Into<String>) -> Self {
        Self {
            tool_id,
            success: false,
            raw_output: raw_output.into(),
            extracted_registers: BTreeMap::new(),
        }
    }

    /// Attaches an extracted register value to carry forward after pruning `raw_output`.
    pub fn with_extracted_register(
        mut self,
        name: impl Into<String>,
        value: impl Into<RegisterValue>,
    ) -> Self {
        self.extracted_registers.insert(name.into(), value.into());
        self
    }
}

/// Pluggable stateless LLM co-processor invoked only inside an active state node.
pub trait CoProcessor {
    fn step(&mut self, request: &NodeRequest) -> Result<CoProcessorResponse, RuntimeError>;
}

/// Pluggable deterministic tool dispatcher for scoped node tools.
pub trait ToolExecutor {
    fn execute(
        &mut self,
        tool: &ScopedTool,
        arguments: &str,
    ) -> Result<ToolExecutionResult, RuntimeError>;
}

/// Deterministic offline [`CoProcessor`] driver for unit and integration testing.
#[derive(Debug, Default)]
pub struct MockCoProcessor {
    scripted: BTreeMap<u32, VecDeque<Result<CoProcessorResponse, String>>>,
    fallback: Option<CoProcessorResponse>,
    recorded_requests: Vec<NodeRequest>,
}

impl MockCoProcessor {
    /// Creates an empty mock co-processor.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues a deterministic response for `node_id` (consumed in FIFO order).
    pub fn enqueue_response(&mut self, node_id: u32, response: CoProcessorResponse) -> &mut Self {
        self.scripted
            .entry(node_id)
            .or_default()
            .push_back(Ok(response));
        self
    }

    /// Queues a deterministic error for `node_id`.
    pub fn enqueue_error(&mut self, node_id: u32, message: impl Into<String>) -> &mut Self {
        self.scripted
            .entry(node_id)
            .or_default()
            .push_back(Err(message.into()));
        self
    }

    /// Configures a fallback response when no scripted response remains for a node.
    pub fn with_fallback(mut self, response: CoProcessorResponse) -> Self {
        self.fallback = Some(response);
        self
    }

    /// Returns all [`NodeRequest`] snapshots received by this mock in execution order.
    pub fn recorded_requests(&self) -> &[NodeRequest] {
        &self.recorded_requests
    }
}

impl CoProcessor for MockCoProcessor {
    fn step(&mut self, request: &NodeRequest) -> Result<CoProcessorResponse, RuntimeError> {
        self.recorded_requests.push(request.clone());
        if let Some(queue) = self.scripted.get_mut(&request.node_id) {
            if let Some(next) = queue.pop_front() {
                return next.map_err(RuntimeError::CoProcessorFailure);
            }
        }
        if let Some(fallback) = &self.fallback {
            return Ok(fallback.clone());
        }
        Err(RuntimeError::CoProcessorFailure(format!(
            "no scripted response queued for node {}",
            request.node_id
        )))
    }
}

/// Recorded tool invocation captured by [`MockToolExecutor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedToolCall {
    pub tool_id: u32,
    pub tool_name: String,
    pub arguments: String,
}

/// Deterministic offline [`ToolExecutor`] driver for unit and integration testing.
#[derive(Debug, Default)]
pub struct MockToolExecutor {
    scripted: BTreeMap<u32, VecDeque<Result<ToolExecutionResult, String>>>,
    recorded_calls: Vec<RecordedToolCall>,
}

impl MockToolExecutor {
    /// Creates an empty mock tool executor.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues a deterministic result for `tool_id` (consumed in FIFO order).
    pub fn enqueue_result(&mut self, tool_id: u32, result: ToolExecutionResult) -> &mut Self {
        self.scripted
            .entry(tool_id)
            .or_default()
            .push_back(Ok(result));
        self
    }

    /// Queues a deterministic tool error for `tool_id`.
    pub fn enqueue_error(&mut self, tool_id: u32, message: impl Into<String>) -> &mut Self {
        self.scripted
            .entry(tool_id)
            .or_default()
            .push_back(Err(message.into()));
        self
    }

    /// Returns all recorded tool calls in execution order.
    pub fn recorded_calls(&self) -> &[RecordedToolCall] {
        &self.recorded_calls
    }
}

impl ToolExecutor for MockToolExecutor {
    fn execute(
        &mut self,
        tool: &ScopedTool,
        arguments: &str,
    ) -> Result<ToolExecutionResult, RuntimeError> {
        self.recorded_calls.push(RecordedToolCall {
            tool_id: tool.tool_id,
            tool_name: tool.name.clone(),
            arguments: arguments.to_string(),
        });
        if let Some(queue) = self.scripted.get_mut(&tool.tool_id) {
            if let Some(next) = queue.pop_front() {
                return next.map_err(RuntimeError::ToolFailure);
            }
        }
        Err(RuntimeError::ToolFailure(format!(
            "no scripted tool result queued for tool {} ({})",
            tool.tool_id, tool.name
        )))
    }
}
