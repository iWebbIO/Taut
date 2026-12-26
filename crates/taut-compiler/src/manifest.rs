use std::collections::HashSet;
use std::fmt;

use taut_format::SideEffectClass;

const DEFAULT_TRIGGER_MIN_CONFIDENCE: f32 = 0.70;
const DEFAULT_TRIGGER_PRIORITY: u16 = 1;
const DEFAULT_ESCAPE_MAX_RETRIES: u8 = 1;
const DEFAULT_ESCAPE_MIN_CONFIDENCE: f32 = 0.65;

/// Line-numbered diagnostic returned when parsing a `.taut.toml` skill manifest fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// 1-indexed source line where the error was detected.
    pub line: usize,
    /// Human-readable diagnostic message.
    pub message: String,
}

impl ParseError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

/// Top-level declarative skill manifest parsed from `.taut.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillManifest {
    pub skill: SkillMeta,
    pub triggers: Vec<TriggerSpec>,
    pub shards: Vec<ShardSpec>,
    pub tools: Vec<ToolSpec>,
    pub nodes: Vec<NodeSpec>,
}

/// `[skill]` metadata block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillMeta {
    pub line: usize,
    pub name: String,
    pub version: String,
    pub entry_node: String,
    pub description: Option<String>,
}

/// `[[triggers]]` routing trigger specification.
#[derive(Debug, Clone, PartialEq)]
pub struct TriggerSpec {
    pub line: usize,
    pub phrase: String,
    pub target_node: String,
    pub scope_node: Option<String>,
    pub min_confidence: f32,
    pub priority: u16,
}

/// `[[shards]]` micro-prompt shard specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardSpec {
    pub line: usize,
    pub id: String,
    pub prompt: String,
    pub minimal_guard: bool,
    pub token_count: u16,
}

/// `[[tools]]` scoped tool definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSpec {
    pub line: usize,
    pub name: String,
    pub schema: String,
    pub side_effect: SideEffectClass,
}

/// `[[nodes]]` state-machine node specification.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeSpec {
    pub line: usize,
    pub id: String,
    pub shard: String,
    pub tools: Vec<String>,
    pub register_reads: Vec<String>,
    pub register_writes: Vec<String>,
    pub merge_into: Option<String>,
    pub escape_policy: EscapePolicySpec,
    pub transitions: Vec<TransitionSpec>,
}

/// Node escape policy parsed from `[[nodes]]`.
#[derive(Debug, Clone, PartialEq)]
pub struct EscapePolicySpec {
    pub max_retries: u8,
    pub min_confidence: f32,
    pub action: EscapeActionSpec,
}

/// Escape action declared on a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EscapeActionSpec {
    EscalateToLlm,
    ReturnError,
    FallbackNode(String),
}

/// `[[nodes.transitions]]` deterministic transition specification.
#[derive(Debug, Clone, PartialEq)]
pub struct TransitionSpec {
    pub line: usize,
    pub priority: u16,
    pub condition: ConditionSpec,
    pub target: TargetSpec,
}

/// Parsed transition condition.
#[derive(Debug, Clone, PartialEq)]
pub enum ConditionSpec {
    ToolSuccess,
    ToolFailure,
    Always,
    MatchOutput(String),
    ConfidenceBelow(f32),
}

/// Parsed transition target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetSpec {
    Node(String),
    Terminal,
    EscapeHatch,
}

/// Deterministically estimates a conservative token count for a prompt shard when
/// `tokens` is omitted in `.taut.toml`.
pub fn estimate_token_count(prompt: &str) -> u16 {
    let mut count: usize = 0;
    for word in prompt.split_whitespace() {
        let chars = word.chars().count();
        // Roughly 1 token per <= 4 chars (matching common BPE word/subword ratios).
        count += chars.div_ceil(4).max(1);
    }
    u16::try_from(count).unwrap_or(u16::MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    None,
    Skill,
    Trigger(usize),
    Shard(usize),
    Tool(usize),
    Node(usize),
    Transition(usize, usize),
}

#[derive(Debug, Default)]
struct SkillBuilder {
    line: usize,
    name: Option<String>,
    version: Option<String>,
    entry_node: Option<String>,
    description: Option<String>,
}

#[derive(Debug, Default)]
struct TriggerBuilder {
    line: usize,
    phrase: Option<String>,
    target_node: Option<String>,
    scope_node: Option<String>,
    min_confidence: Option<f32>,
    priority: Option<u16>,
}

#[derive(Debug, Default)]
struct ShardBuilder {
    line: usize,
    id: Option<String>,
    prompt: Option<String>,
    minimal_guard: Option<bool>,
    tokens: Option<u16>,
}

#[derive(Debug, Default)]
struct ToolBuilder {
    line: usize,
    name: Option<String>,
    schema: Option<String>,
    side_effect: Option<SideEffectClass>,
}

#[derive(Debug, Default)]
struct NodeBuilder {
    line: usize,
    id: Option<String>,
    shard: Option<String>,
    tools: Option<Vec<String>>,
    register_reads: Option<Vec<String>>,
    register_writes: Option<Vec<String>>,
    merge_into: Option<String>,
    max_retries: Option<u8>,
    min_confidence: Option<f32>,
    escape_action: Option<EscapeActionSpec>,
    transitions: Vec<TransitionBuilder>,
}

#[derive(Debug, Default)]
struct TransitionBuilder {
    line: usize,
    priority: Option<u16>,
    condition: Option<ConditionSpec>,
    target: Option<TargetSpec>,
}

/// Parses a declarative `.taut.toml` skill manifest with line-numbered diagnostics.
pub fn parse_manifest(source: &str) -> Result<SkillManifest, ParseError> {
    let lines: Vec<&str> = source.lines().collect();
    let mut idx = 0;

    let mut current_section = Section::None;
    let mut seen_keys: HashSet<String> = HashSet::new();

    let mut skill: Option<SkillBuilder> = None;
    let mut triggers: Vec<TriggerBuilder> = Vec::new();
    let mut shards: Vec<ShardBuilder> = Vec::new();
    let mut tools: Vec<ToolBuilder> = Vec::new();
    let mut nodes: Vec<NodeBuilder> = Vec::new();

    while idx < lines.len() {
        let line_no = idx + 1;
        let stripped = strip_comment(lines[idx]).trim();
        idx += 1;

        if stripped.is_empty() {
            continue;
        }

        if stripped.starts_with('[') {
            seen_keys.clear();
            if stripped.starts_with("[[") && stripped.ends_with("]]") {
                let name = stripped[2..stripped.len() - 2].trim();
                match name {
                    "triggers" => {
                        triggers.push(TriggerBuilder {
                            line: line_no,
                            ..Default::default()
                        });
                        current_section = Section::Trigger(triggers.len() - 1);
                    }
                    "shards" => {
                        shards.push(ShardBuilder {
                            line: line_no,
                            ..Default::default()
                        });
                        current_section = Section::Shard(shards.len() - 1);
                    }
                    "tools" => {
                        tools.push(ToolBuilder {
                            line: line_no,
                            ..Default::default()
                        });
                        current_section = Section::Tool(tools.len() - 1);
                    }
                    "nodes" => {
                        nodes.push(NodeBuilder {
                            line: line_no,
                            ..Default::default()
                        });
                        current_section = Section::Node(nodes.len() - 1);
                    }
                    "nodes.transitions" => {
                        let Some(node_idx) = nodes.len().checked_sub(1) else {
                            return Err(ParseError::new(
                                line_no,
                                "[[nodes.transitions]] must follow a [[nodes]] section",
                            ));
                        };
                        nodes[node_idx].transitions.push(TransitionBuilder {
                            line: line_no,
                            ..Default::default()
                        });
                        let trans_idx = nodes[node_idx].transitions.len() - 1;
                        current_section = Section::Transition(node_idx, trans_idx);
                    }
                    other => {
                        return Err(ParseError::new(
                            line_no,
                            format!("unknown array section [[{other}]]"),
                        ));
                    }
                }
            } else if stripped.ends_with(']') {
                let name = stripped[1..stripped.len() - 1].trim();
                match name {
                    "skill" => {
                        if skill.is_some() {
                            return Err(ParseError::new(line_no, "duplicate [skill] section"));
                        }
                        skill = Some(SkillBuilder {
                            line: line_no,
                            ..Default::default()
                        });
                        current_section = Section::Skill;
                    }
                    other => {
                        return Err(ParseError::new(
                            line_no,
                            format!("unknown table section [{other}]"),
                        ));
                    }
                }
            } else {
                return Err(ParseError::new(line_no, "malformed section header"));
            }
            continue;
        }

        if current_section == Section::None {
            return Err(ParseError::new(
                line_no,
                "key-value pair found before any section header",
            ));
        }

        let Some((raw_key, raw_val)) = stripped.split_once('=') else {
            return Err(ParseError::new(
                line_no,
                "expected `key = value` assignment",
            ));
        };
        let key = raw_key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(ParseError::new(
                line_no,
                format!("invalid key name `{key}`"),
            ));
        }
        if !seen_keys.insert(key.to_owned()) {
            return Err(ParseError::new(
                line_no,
                format!("duplicate key `{key}` in section"),
            ));
        }

        let mut value_buf = raw_val.trim().to_owned();
        if value_buf.starts_with('[') && !array_is_closed(&value_buf) {
            while idx < lines.len() && !array_is_closed(&value_buf) {
                let cont = strip_comment(lines[idx]).trim();
                idx += 1;
                if !cont.is_empty() {
                    value_buf.push(' ');
                    value_buf.push_str(cont);
                }
            }
            if !array_is_closed(&value_buf) {
                return Err(ParseError::new(line_no, "unterminated array literal"));
            }
        }
        let val = value_buf.trim();

        match current_section {
            Section::None => unreachable!(),
            Section::Skill => {
                let s = skill.as_mut().expect("skill initialized");
                match key {
                    "name" => s.name = Some(parse_string(val, line_no)?),
                    "version" => s.version = Some(parse_string(val, line_no)?),
                    "entry_node" => s.entry_node = Some(parse_string(val, line_no)?),
                    "description" => s.description = Some(parse_string(val, line_no)?),
                    _ => {
                        return Err(ParseError::new(
                            line_no,
                            format!("unknown key `{key}` in [skill]"),
                        ))
                    }
                }
            }
            Section::Trigger(i) => {
                let t = &mut triggers[i];
                match key {
                    "phrase" => t.phrase = Some(parse_string(val, line_no)?),
                    "target_node" => t.target_node = Some(parse_string(val, line_no)?),
                    "scope_node" => {
                        let s = parse_string(val, line_no)?;
                        t.scope_node = if s.is_empty() { None } else { Some(s) };
                    }
                    "min_confidence" => t.min_confidence = Some(parse_f32(val, line_no)?),
                    "priority" => t.priority = Some(parse_u16(val, line_no)?),
                    _ => {
                        return Err(ParseError::new(
                            line_no,
                            format!("unknown key `{key}` in [[triggers]]"),
                        ))
                    }
                }
            }
            Section::Shard(i) => {
                let s = &mut shards[i];
                match key {
                    "id" => s.id = Some(parse_string(val, line_no)?),
                    "prompt" => s.prompt = Some(parse_string(val, line_no)?),
                    "minimal_guard" => s.minimal_guard = Some(parse_bool(val, line_no)?),
                    "tokens" => s.tokens = Some(parse_u16(val, line_no)?),
                    _ => {
                        return Err(ParseError::new(
                            line_no,
                            format!("unknown key `{key}` in [[shards]]"),
                        ))
                    }
                }
            }
            Section::Tool(i) => {
                let t = &mut tools[i];
                match key {
                    "name" => t.name = Some(parse_string(val, line_no)?),
                    "schema" => t.schema = Some(parse_string(val, line_no)?),
                    "side_effect" => {
                        let raw = parse_string(val, line_no)?;
                        t.side_effect = Some(parse_side_effect(&raw, line_no)?);
                    }
                    _ => {
                        return Err(ParseError::new(
                            line_no,
                            format!("unknown key `{key}` in [[tools]]"),
                        ))
                    }
                }
            }
            Section::Node(i) => {
                let n = &mut nodes[i];
                match key {
                    "id" => n.id = Some(parse_string(val, line_no)?),
                    "shard" => n.shard = Some(parse_string(val, line_no)?),
                    "tools" => n.tools = Some(parse_string_array(val, line_no)?),
                    "register_reads" => n.register_reads = Some(parse_string_array(val, line_no)?),
                    "register_writes" => {
                        n.register_writes = Some(parse_string_array(val, line_no)?)
                    }
                    "merge_into" => {
                        let s = parse_string(val, line_no)?;
                        n.merge_into = if s.is_empty() { None } else { Some(s) };
                    }
                    "max_retries" => n.max_retries = Some(parse_u8(val, line_no)?),
                    "min_confidence" => n.min_confidence = Some(parse_f32(val, line_no)?),
                    "escape_action" => {
                        let raw = parse_string(val, line_no)?;
                        n.escape_action = Some(parse_escape_action(&raw, line_no)?);
                    }
                    _ => {
                        return Err(ParseError::new(
                            line_no,
                            format!("unknown key `{key}` in [[nodes]]"),
                        ))
                    }
                }
            }
            Section::Transition(ni, ti) => {
                let tr = &mut nodes[ni].transitions[ti];
                match key {
                    "priority" => tr.priority = Some(parse_u16(val, line_no)?),
                    "condition" => {
                        let raw = parse_string(val, line_no)?;
                        tr.condition = Some(parse_condition(&raw, line_no)?);
                    }
                    "target" => {
                        let raw = parse_string(val, line_no)?;
                        tr.target = Some(parse_target(&raw, line_no)?);
                    }
                    _ => {
                        return Err(ParseError::new(
                            line_no,
                            format!("unknown key `{key}` in [[nodes.transitions]]"),
                        ))
                    }
                }
            }
        }
    }

    finalize_manifest(skill, triggers, shards, tools, nodes)
}

fn finalize_manifest(
    skill: Option<SkillBuilder>,
    triggers: Vec<TriggerBuilder>,
    shards: Vec<ShardBuilder>,
    tools: Vec<ToolBuilder>,
    nodes: Vec<NodeBuilder>,
) -> Result<SkillManifest, ParseError> {
    let sb = skill.ok_or_else(|| ParseError::new(1, "missing required [skill] section"))?;
    let skill_meta = SkillMeta {
        line: sb.line,
        name: require_non_empty(sb.name, sb.line, "[skill].name")?,
        version: require_non_empty(sb.version, sb.line, "[skill].version")?,
        entry_node: require_non_empty(sb.entry_node, sb.line, "[skill].entry_node")?,
        description: sb.description,
    };

    let mut out_triggers = Vec::with_capacity(triggers.len());
    for t in triggers {
        out_triggers.push(TriggerSpec {
            line: t.line,
            phrase: require_non_empty(t.phrase, t.line, "[[triggers]].phrase")?,
            target_node: require_non_empty(t.target_node, t.line, "[[triggers]].target_node")?,
            scope_node: t.scope_node,
            min_confidence: t.min_confidence.unwrap_or(DEFAULT_TRIGGER_MIN_CONFIDENCE),
            priority: t.priority.unwrap_or(DEFAULT_TRIGGER_PRIORITY),
        });
    }

    let mut out_shards = Vec::with_capacity(shards.len());
    for s in shards {
        let prompt = require_non_empty(s.prompt, s.line, "[[shards]].prompt")?;
        let token_count = s.tokens.unwrap_or_else(|| estimate_token_count(&prompt));
        out_shards.push(ShardSpec {
            line: s.line,
            id: require_non_empty(s.id, s.line, "[[shards]].id")?,
            prompt,
            minimal_guard: s.minimal_guard.unwrap_or(false),
            token_count,
        });
    }

    let mut out_tools = Vec::with_capacity(tools.len());
    for t in tools {
        out_tools.push(ToolSpec {
            line: t.line,
            name: require_non_empty(t.name, t.line, "[[tools]].name")?,
            schema: require_non_empty(t.schema, t.line, "[[tools]].schema")?,
            side_effect: t.side_effect.unwrap_or(SideEffectClass::ReadOnly),
        });
    }

    let mut out_nodes = Vec::with_capacity(nodes.len());
    for n in nodes {
        let mut out_transitions = Vec::with_capacity(n.transitions.len());
        for (idx, tr) in n.transitions.into_iter().enumerate() {
            let default_priority = u16::try_from(idx + 1).unwrap_or(u16::MAX);
            out_transitions.push(TransitionSpec {
                line: tr.line,
                priority: tr.priority.unwrap_or(default_priority),
                condition: tr.condition.ok_or_else(|| {
                    ParseError::new(tr.line, "missing required key `condition` in transition")
                })?,
                target: tr.target.ok_or_else(|| {
                    ParseError::new(tr.line, "missing required key `target` in transition")
                })?,
            });
        }

        out_nodes.push(NodeSpec {
            line: n.line,
            id: require_non_empty(n.id, n.line, "[[nodes]].id")?,
            shard: require_non_empty(n.shard, n.line, "[[nodes]].shard")?,
            tools: n.tools.unwrap_or_default(),
            register_reads: n.register_reads.unwrap_or_default(),
            register_writes: n.register_writes.unwrap_or_default(),
            merge_into: n.merge_into,
            escape_policy: EscapePolicySpec {
                max_retries: n.max_retries.unwrap_or(DEFAULT_ESCAPE_MAX_RETRIES),
                min_confidence: n.min_confidence.unwrap_or(DEFAULT_ESCAPE_MIN_CONFIDENCE),
                action: n.escape_action.unwrap_or(EscapeActionSpec::EscalateToLlm),
            },
            transitions: out_transitions,
        });
    }

    Ok(SkillManifest {
        skill: skill_meta,
        triggers: out_triggers,
        shards: out_shards,
        tools: out_tools,
        nodes: out_nodes,
    })
}

fn require_non_empty(val: Option<String>, line: usize, field: &str) -> Result<String, ParseError> {
    match val {
        Some(s) if !s.trim().is_empty() => Ok(s),
        Some(_) => Err(ParseError::new(line, format!("{field} cannot be empty"))),
        None => Err(ParseError::new(line, format!("missing required {field}"))),
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &line[..i],
                _ => {}
            }
        }
    }
    line
}

fn array_is_closed(s: &str) -> bool {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut depth: i32 = 0;
    for ch in s.chars() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
        }
    }
    !in_double && !in_single && depth <= 0
}

fn parse_string(raw: &str, line: usize) -> Result<String, ParseError> {
    if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        return Ok(raw[1..raw.len() - 1].to_owned());
    }
    if !(raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2) {
        return Err(ParseError::new(
            line,
            format!("expected quoted string literal, got `{raw}`"),
        ));
    }
    let inner = &raw[1..raw.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    return Err(ParseError::new(
                        line,
                        format!("unsupported escape sequence `\\{other}`"),
                    ))
                }
                None => return Err(ParseError::new(line, "unterminated string escape")),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn parse_string_array(raw: &str, line: usize) -> Result<Vec<String>, ParseError> {
    if !(raw.starts_with('[') && raw.ends_with(']')) {
        return Err(ParseError::new(
            line,
            format!("expected string array `[...]`, got `{raw}`"),
        ));
    }
    let inner = raw[1..raw.len() - 1].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }

    let mut items = Vec::new();
    let mut start = 0;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for (i, ch) in inner.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                ',' => {
                    let elem = inner[start..i].trim();
                    if !elem.is_empty() {
                        items.push(parse_string(elem, line)?);
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
    }

    if in_double || in_single {
        return Err(ParseError::new(line, "unterminated string inside array"));
    }

    let tail = inner[start..].trim();
    if !tail.is_empty() {
        items.push(parse_string(tail, line)?);
    }
    Ok(items)
}

fn parse_bool(raw: &str, line: usize) -> Result<bool, ParseError> {
    match raw {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(ParseError::new(
            line,
            format!("expected boolean `true` or `false`, got `{raw}`"),
        )),
    }
}

fn parse_u8(raw: &str, line: usize) -> Result<u8, ParseError> {
    raw.parse::<u8>().map_err(|_| {
        ParseError::new(
            line,
            format!("expected unsigned 8-bit integer, got `{raw}`"),
        )
    })
}

fn parse_u16(raw: &str, line: usize) -> Result<u16, ParseError> {
    raw.parse::<u16>().map_err(|_| {
        ParseError::new(
            line,
            format!("expected unsigned 16-bit integer, got `{raw}`"),
        )
    })
}

fn parse_f32(raw: &str, line: usize) -> Result<f32, ParseError> {
    let val = raw
        .parse::<f32>()
        .map_err(|_| ParseError::new(line, format!("expected float, got `{raw}`")))?;
    if !val.is_finite() {
        return Err(ParseError::new(line, format!("non-finite float `{raw}`")));
    }
    Ok(val)
}

fn parse_side_effect(raw: &str, line: usize) -> Result<SideEffectClass, ParseError> {
    match raw {
        "read_only" => Ok(SideEffectClass::ReadOnly),
        "state_mutating" => Ok(SideEffectClass::StateMutating),
        "external_irreversible" => Ok(SideEffectClass::ExternalIrreversible),
        _ => Err(ParseError::new(
            line,
            format!(
                "invalid side_effect `{raw}` (expected read_only, state_mutating, or external_irreversible)"
            ),
        )),
    }
}

fn parse_escape_action(raw: &str, line: usize) -> Result<EscapeActionSpec, ParseError> {
    if raw == "escalate_to_llm" {
        Ok(EscapeActionSpec::EscalateToLlm)
    } else if raw == "return_error" {
        Ok(EscapeActionSpec::ReturnError)
    } else if let Some(node_id) = raw.strip_prefix("fallback_node:") {
        let trimmed = node_id.trim();
        if trimmed.is_empty() {
            return Err(ParseError::new(
                line,
                "fallback_node: requires a non-empty target node id",
            ));
        }
        Ok(EscapeActionSpec::FallbackNode(trimmed.to_owned()))
    } else {
        Err(ParseError::new(
            line,
            format!(
                "invalid escape_action `{raw}` (expected escalate_to_llm, return_error, or fallback_node:<id>)"
            ),
        ))
    }
}

fn parse_condition(raw: &str, line: usize) -> Result<ConditionSpec, ParseError> {
    if raw == "tool_success" {
        Ok(ConditionSpec::ToolSuccess)
    } else if raw == "tool_failure" {
        Ok(ConditionSpec::ToolFailure)
    } else if raw == "always" {
        Ok(ConditionSpec::Always)
    } else if let Some(pattern) = raw.strip_prefix("match_output:") {
        if pattern.is_empty() {
            return Err(ParseError::new(
                line,
                "match_output: requires a non-empty pattern",
            ));
        }
        Ok(ConditionSpec::MatchOutput(pattern.to_owned()))
    } else if let Some(num) = raw.strip_prefix("confidence_below:") {
        let threshold = parse_f32(num.trim(), line)?;
        Ok(ConditionSpec::ConfidenceBelow(threshold))
    } else {
        Err(ParseError::new(
            line,
            format!("invalid transition condition `{raw}`"),
        ))
    }
}

fn parse_target(raw: &str, line: usize) -> Result<TargetSpec, ParseError> {
    if raw == "terminal" {
        Ok(TargetSpec::Terminal)
    } else if raw == "escape_hatch" {
        Ok(TargetSpec::EscapeHatch)
    } else if let Some(node_id) = raw.strip_prefix("node:") {
        let trimmed = node_id.trim();
        if trimmed.is_empty() {
            return Err(ParseError::new(
                line,
                "node: target requires a non-empty node id",
            ));
        }
        Ok(TargetSpec::Node(trimmed.to_owned()))
    } else {
        Err(ParseError::new(
            line,
            format!(
                "invalid transition target `{raw}` (expected node:<id>, terminal, or escape_hatch)"
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_MANIFEST: &str = r#"
# Reference refund skill manifest
[skill]
name = "billing.refund"
version = "1.0.0"
entry_node = "lookup"
description = "Process damaged order refunds with #0 idle tokens"

[[triggers]]
phrase = "issue refund for damaged order"
target_node = "lookup"
min_confidence = 0.78
priority = 10

[[triggers]]
phrase = "confirm full refund payout"
target_node = "execute_refund"
scope_node = "lookup"

[[shards]]
id = "lookup_prompt"
prompt = "Extract order_id from user intent and call lookup_order.\nWrite order_status."
tokens = 42

[[shards]]
id = "guard_prompt"
prompt = "Escalate if policy fails."
minimal_guard = true

[[tools]]
name = "lookup_order"
schema = '{"order_id":"string"}'
side_effect = "read_only"

[[tools]]
name = "issue_refund"
schema = '{"order_id":"string","amount_cents":"u64"}'
side_effect = "external_irreversible"

[[nodes]]
id = "lookup"
shard = "lookup_prompt"
tools = [
  "lookup_order",
]
register_reads = ["user_prompt"]
register_writes = ["order_id", "order_status"]
max_retries = 2
min_confidence = 0.70
escape_action = "fallback_node:guard"

[[nodes.transitions]]
condition = "tool_success"
target = "node:execute_refund"

[[nodes.transitions]]
priority = 5
condition = "confidence_below:0.65"
target = "escape_hatch"

[[nodes]]
id = "execute_refund"
shard = "guard_prompt"
tools = ["issue_refund"]

[[nodes.transitions]]
condition = "match_output:APPROVED"
target = "terminal"
"#;

    #[test]
    fn parses_complete_manifest_with_defaults_escapes_and_multiline_arrays() {
        let m = parse_manifest(SAMPLE_MANIFEST).unwrap();
        assert_eq!(m.skill.name, "billing.refund");
        assert_eq!(m.skill.version, "1.0.0");
        assert_eq!(m.skill.entry_node, "lookup");
        assert_eq!(
            m.skill.description.as_deref(),
            Some("Process damaged order refunds with #0 idle tokens")
        );

        assert_eq!(m.triggers.len(), 2);
        assert_eq!(m.triggers[0].scope_node, None);
        assert!((m.triggers[0].min_confidence - 0.78).abs() < 1e-6);
        assert_eq!(m.triggers[0].priority, 10);
        assert_eq!(m.triggers[1].scope_node.as_deref(), Some("lookup"));
        assert!((m.triggers[1].min_confidence - DEFAULT_TRIGGER_MIN_CONFIDENCE).abs() < 1e-6);
        assert_eq!(m.triggers[1].priority, DEFAULT_TRIGGER_PRIORITY);

        assert_eq!(m.shards.len(), 2);
        assert_eq!(m.shards[0].token_count, 42);
        assert!(m.shards[0].prompt.contains('\n'));
        assert!(m.shards[1].minimal_guard);
        assert!(m.shards[1].token_count > 0);

        assert_eq!(m.tools.len(), 2);
        assert_eq!(m.tools[0].schema, r#"{"order_id":"string"}"#);
        assert_eq!(m.tools[0].side_effect, SideEffectClass::ReadOnly);
        assert_eq!(
            m.tools[1].side_effect,
            SideEffectClass::ExternalIrreversible
        );

        assert_eq!(m.nodes.len(), 2);
        assert_eq!(m.nodes[0].tools, vec!["lookup_order"]);
        assert_eq!(
            m.nodes[0].escape_policy.action,
            EscapeActionSpec::FallbackNode("guard".to_owned())
        );
        assert_eq!(m.nodes[0].transitions.len(), 2);
        assert_eq!(m.nodes[0].transitions[0].priority, 1);
        assert_eq!(
            m.nodes[0].transitions[0].target,
            TargetSpec::Node("execute_refund".to_owned())
        );
        assert_eq!(m.nodes[0].transitions[1].priority, 5);
        assert_eq!(
            m.nodes[0].transitions[1].condition,
            ConditionSpec::ConfidenceBelow(0.65)
        );
        assert_eq!(m.nodes[1].transitions[0].target, TargetSpec::Terminal);
    }

    #[test]
    fn reports_accurate_line_numbers_on_syntax_and_schema_errors() {
        let bad_key = "[skill]\nname = \"a\"\nunknown_field = \"x\"\n";
        let err = parse_manifest(bad_key).unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.message.contains("unknown key `unknown_field`"));

        let orphan_transition = "[skill]\nname = \"a\"\nversion = \"1\"\nentry_node = \"n\"\n[[nodes.transitions]]\ncondition = \"always\"\n";
        let err = parse_manifest(orphan_transition).unwrap_err();
        assert_eq!(err.line, 5);
        assert!(err.message.contains("must follow a [[nodes]] section"));

        let dup_key = "[skill]\nname = \"a\"\nname = \"b\"\n";
        let err = parse_manifest(dup_key).unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.message.contains("duplicate key `name`"));

        let bad_side_effect =
            "[skill]\nname = \"a\"\nversion = \"1\"\nentry_node = \"n\"\n[[tools]]\nname = \"t\"\nschema = '{}'\nside_effect = \"magic\"\n";
        let err = parse_manifest(bad_side_effect).unwrap_err();
        assert_eq!(err.line, 8);
        assert!(err.message.contains("invalid side_effect"));

        let missing_skill = "[[shards]]\nid = \"s\"\nprompt = \"hello\"\n";
        let err = parse_manifest(missing_skill).unwrap_err();
        assert_eq!(err.line, 1);
        assert!(err.message.contains("missing required [skill]"));
    }
}
