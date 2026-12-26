use std::collections::BTreeMap;
use std::fmt;

use taut_format::EscapeAction;

use crate::{ExecutionTrace, TokenBudgetSummary, TraceEvent, TraceEventKind};

/// Error returned when parsing an exported NDJSON [`ExecutionTrace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ReplayParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "trace NDJSON line {}: {}", self.line, self.message)
        } else {
            write!(f, "trace NDJSON error: {}", self.message)
        }
    }
}

impl std::error::Error for ReplayParseError {}

/// Policy controlling strictness of deterministic trace replay verification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplayConfig {
    /// Require the replayed bundle's `bundle_name` to match the recorded trace.
    pub require_same_bundle_name: bool,
    /// Maximum tolerated absolute delta in total shard tokens (`0` = exact match).
    pub max_shard_token_delta: usize,
    /// Maximum tolerated absolute delta in total JIT prompt tokens (`0` = exact match).
    pub max_prompt_token_delta: usize,
}

/// A single regression or divergence detected while replaying an [`ExecutionTrace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayMismatch {
    pub category: &'static str,
    pub detail: String,
}

/// Outcome of verifying a fresh [`ExecutionTrace`] against a recorded baseline trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayVerification {
    pub passed: bool,
    pub expected_bundle: String,
    pub actual_bundle: String,
    pub expected_events: usize,
    pub actual_events: usize,
    pub expected_budget: TokenBudgetSummary,
    pub actual_budget: TokenBudgetSummary,
    pub mismatches: Vec<ReplayMismatch>,
}

/// Parses an NDJSON execution trace produced by [`ExecutionTrace::to_json_lines`].
pub fn parse_trace_ndjson(input: &str) -> Result<ExecutionTrace, ReplayParseError> {
    let mut bundle_name: Option<String> = None;
    let mut events = Vec::new();
    let mut budget: Option<TokenBudgetSummary> = None;

    for (idx, raw_line) in input.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let fields = parse_flat_json_object(trimmed, line_no)?;
        let event_type = get_str(&fields, "event", line_no)?;

        if event_type == "budget_summary" {
            let name = get_str(&fields, "bundle", line_no)?;
            if bundle_name.is_none() {
                bundle_name = Some(name);
            }
            budget = Some(TokenBudgetSummary {
                idle_context_tokens: get_usize(&fields, "idle_context_tokens", line_no)?,
                routing_llm_tokens: get_usize(&fields, "routing_llm_tokens", line_no)?,
                total_shard_tokens: get_usize(&fields, "total_shard_tokens", line_no)?,
                total_prompt_tokens: get_usize(&fields, "total_prompt_tokens", line_no)?,
                escalation_llm_tokens: get_usize(&fields, "escalation_llm_tokens", line_no)?,
                total_pruned_bytes: get_usize(&fields, "total_pruned_bytes", line_no)?,
                total_pruned_tokens: get_usize(&fields, "total_pruned_tokens", line_no)?,
                total_retained_register_tokens: get_usize(
                    &fields,
                    "total_retained_register_tokens",
                    line_no,
                )?,
                net_pruning_tokens_saved: get_usize(&fields, "net_pruning_tokens_saved", line_no)?,
            });
            continue;
        }

        let seq = get_usize(&fields, "seq", line_no)?;
        let kind = match event_type.as_str() {
            "local_route" => {
                let name = get_str(&fields, "bundle", line_no)?;
                if bundle_name.is_none() {
                    bundle_name = Some(name);
                }
                TraceEventKind::LocalRoute {
                    matched: get_bool(&fields, "matched", line_no)?,
                    target_node_id: get_opt_u32(&fields, "target_node_id", line_no)?,
                    confidence: get_opt_f32(&fields, "confidence", line_no)?,
                    llm_tokens: get_usize(&fields, "llm_tokens", line_no)?,
                }
            }
            "node_executed" => TraceEventKind::NodeExecuted {
                step_index: get_usize(&fields, "step_index", line_no)?,
                node_id: get_u32(&fields, "node_id", line_no)?,
                attempt: get_u8(&fields, "attempt", line_no)?,
                shard_tokens: get_u16(&fields, "shard_tokens", line_no)?,
                prompt_tokens: get_usize(&fields, "prompt_tokens", line_no)?,
                scoped_tool_count: get_usize(&fields, "scoped_tool_count", line_no)?,
                confidence: get_f32(&fields, "confidence", line_no)?,
            },
            "tool_dispatched" => TraceEventKind::ToolDispatched {
                step_index: get_usize(&fields, "step_index", line_no)?,
                node_id: get_u32(&fields, "node_id", line_no)?,
                tool_id: get_u32(&fields, "tool_id", line_no)?,
                succeeded: get_bool(&fields, "succeeded", line_no)?,
                pruned_bytes: get_usize(&fields, "pruned_bytes", line_no)?,
                pruned_tokens: get_usize(&fields, "pruned_tokens", line_no)?,
                net_tokens_saved: get_usize(&fields, "net_tokens_saved", line_no)?,
            },
            "tool_policy_blocked" => TraceEventKind::ToolPolicyBlocked {
                step_index: get_usize(&fields, "step_index", line_no)?,
                node_id: get_u32(&fields, "node_id", line_no)?,
                tool_id: get_u32(&fields, "tool_id", line_no)?,
                tool_name: get_str(&fields, "tool_name", line_no)?,
                reason: get_str(&fields, "reason", line_no)?,
            },
            "fallback_transition" => TraceEventKind::FallbackTransition {
                from_node_id: get_u32(&fields, "from_node_id", line_no)?,
                to_node_id: get_u32(&fields, "to_node_id", line_no)?,
                reason: get_str(&fields, "reason", line_no)?,
            },
            "escape_triggered" => TraceEventKind::EscapeTriggered {
                action: parse_escape_action(&get_str(&fields, "action", line_no)?, line_no)?,
                reason: get_str(&fields, "reason", line_no)?,
                escalated: get_bool(&fields, "escalated", line_no)?,
                escalation_tokens: get_usize(&fields, "escalation_tokens", line_no)?,
            },
            "turn_finished" => TraceEventKind::TurnFinished {
                final_node_id: get_opt_u32(&fields, "final_node_id", line_no)?,
                completed: get_bool(&fields, "completed", line_no)?,
                escalated: get_bool(&fields, "escalated", line_no)?,
            },
            other => {
                return Err(ReplayParseError {
                    line: line_no,
                    message: format!("unknown trace event type '{other}'"),
                });
            }
        };

        events.push(TraceEvent { seq, kind });
    }

    let Some(budget) = budget else {
        return Err(ReplayParseError {
            line: 0,
            message: "trace is missing required 'budget_summary' record".to_string(),
        });
    };

    Ok(ExecutionTrace {
        bundle_name: bundle_name.unwrap_or_default(),
        events,
        budget,
    })
}

/// Verifies that an `actual` replayed [`ExecutionTrace`] matches the `expected` baseline trace.
pub fn verify_trace_replay(
    expected: &ExecutionTrace,
    actual: &ExecutionTrace,
    config: &ReplayConfig,
) -> ReplayVerification {
    let mut mismatches = Vec::new();

    if config.require_same_bundle_name && expected.bundle_name != actual.bundle_name {
        mismatches.push(ReplayMismatch {
            category: "bundle_name",
            detail: format!(
                "expected bundle '{}', got '{}'",
                expected.bundle_name, actual.bundle_name
            ),
        });
    }

    if actual.budget.idle_context_tokens != 0 {
        mismatches.push(ReplayMismatch {
            category: "invariant",
            detail: format!(
                "actual idle_context_tokens must be 0, got {}",
                actual.budget.idle_context_tokens
            ),
        });
    }
    if actual.budget.routing_llm_tokens != 0 {
        mismatches.push(ReplayMismatch {
            category: "invariant",
            detail: format!(
                "actual routing_llm_tokens must be 0, got {}",
                actual.budget.routing_llm_tokens
            ),
        });
    }

    if expected.events.len() != actual.events.len() {
        mismatches.push(ReplayMismatch {
            category: "event_count",
            detail: format!(
                "expected {} trace event(s), got {}",
                expected.events.len(),
                actual.events.len()
            ),
        });
    }

    for (idx, (exp, act)) in expected.events.iter().zip(actual.events.iter()).enumerate() {
        compare_event(idx, &exp.kind, &act.kind, &mut mismatches);
    }

    let shard_delta = expected
        .budget
        .total_shard_tokens
        .abs_diff(actual.budget.total_shard_tokens);
    if shard_delta > config.max_shard_token_delta {
        mismatches.push(ReplayMismatch {
            category: "budget",
            detail: format!(
                "total_shard_tokens drifted: expected {}, got {} (delta {}, max allowed {})",
                expected.budget.total_shard_tokens,
                actual.budget.total_shard_tokens,
                shard_delta,
                config.max_shard_token_delta
            ),
        });
    }

    let prompt_delta = expected
        .budget
        .total_prompt_tokens
        .abs_diff(actual.budget.total_prompt_tokens);
    if prompt_delta > config.max_prompt_token_delta {
        mismatches.push(ReplayMismatch {
            category: "budget",
            detail: format!(
                "total_prompt_tokens drifted: expected {}, got {} (delta {}, max allowed {})",
                expected.budget.total_prompt_tokens,
                actual.budget.total_prompt_tokens,
                prompt_delta,
                config.max_prompt_token_delta
            ),
        });
    }

    ReplayVerification {
        passed: mismatches.is_empty(),
        expected_bundle: expected.bundle_name.clone(),
        actual_bundle: actual.bundle_name.clone(),
        expected_events: expected.events.len(),
        actual_events: actual.events.len(),
        expected_budget: expected.budget.clone(),
        actual_budget: actual.budget.clone(),
        mismatches,
    }
}

fn compare_event(
    idx: usize,
    exp: &TraceEventKind,
    act: &TraceEventKind,
    mismatches: &mut Vec<ReplayMismatch>,
) {
    match (exp, act) {
        (
            TraceEventKind::LocalRoute {
                matched: em,
                target_node_id: et,
                llm_tokens: el,
                ..
            },
            TraceEventKind::LocalRoute {
                matched: am,
                target_node_id: at,
                llm_tokens: al,
                ..
            },
        ) => {
            if em != am || et != at || el != al {
                mismatches.push(ReplayMismatch {
                    category: "routing",
                    detail: format!(
                        "event #{idx} local_route diverged: expected (matched={em}, target={et:?}, llm_tokens={el}), got (matched={am}, target={at:?}, llm_tokens={al})"
                    ),
                });
            }
        }
        (
            TraceEventKind::NodeExecuted {
                step_index: es,
                node_id: en,
                attempt: ea,
                scoped_tool_count: etc,
                ..
            },
            TraceEventKind::NodeExecuted {
                step_index: a_s,
                node_id: an,
                attempt: aa,
                scoped_tool_count: atc,
                ..
            },
        ) => {
            if es != a_s || en != an || ea != aa || etc != atc {
                mismatches.push(ReplayMismatch {
                    category: "node_execution",
                    detail: format!(
                        "event #{idx} node_executed diverged: expected (step={es}, node={en}, attempt={ea}, tools={etc}), got (step={a_s}, node={an}, attempt={aa}, tools={atc})"
                    ),
                });
            }
        }
        (
            TraceEventKind::ToolDispatched {
                step_index: es,
                node_id: en,
                tool_id: et,
                succeeded: eok,
                ..
            },
            TraceEventKind::ToolDispatched {
                step_index: a_s,
                node_id: an,
                tool_id: at,
                succeeded: aok,
                ..
            },
        ) => {
            if es != a_s || en != an || et != at || eok != aok {
                mismatches.push(ReplayMismatch {
                    category: "tool_dispatch",
                    detail: format!(
                        "event #{idx} tool_dispatched diverged: expected (step={es}, node={en}, tool={et}, ok={eok}), got (step={a_s}, node={an}, tool={at}, ok={aok})"
                    ),
                });
            }
        }
        (
            TraceEventKind::ToolPolicyBlocked {
                step_index: es,
                node_id: en,
                tool_id: et,
                tool_name: etn,
                ..
            },
            TraceEventKind::ToolPolicyBlocked {
                step_index: a_s,
                node_id: an,
                tool_id: at,
                tool_name: atn,
                ..
            },
        ) => {
            if es != a_s || en != an || et != at || etn != atn {
                mismatches.push(ReplayMismatch {
                    category: "tool_policy",
                    detail: format!(
                        "event #{idx} tool_policy_blocked diverged: expected (step={es}, node={en}, tool={et} '{etn}'), got (step={a_s}, node={an}, tool={at} '{atn}')"
                    ),
                });
            }
        }
        (
            TraceEventKind::FallbackTransition {
                from_node_id: ef,
                to_node_id: et,
                ..
            },
            TraceEventKind::FallbackTransition {
                from_node_id: af,
                to_node_id: at,
                ..
            },
        ) => {
            if ef != af || et != at {
                mismatches.push(ReplayMismatch {
                    category: "fallback",
                    detail: format!(
                        "event #{idx} fallback_transition diverged: expected N{ef}->N{et}, got N{af}->N{at}"
                    ),
                });
            }
        }
        (
            TraceEventKind::EscapeTriggered {
                action: ea,
                escalated: eesc,
                ..
            },
            TraceEventKind::EscapeTriggered {
                action: aa,
                escalated: aesc,
                ..
            },
        ) => {
            if ea != aa || eesc != aesc {
                mismatches.push(ReplayMismatch {
                    category: "escape",
                    detail: format!(
                        "event #{idx} escape_triggered diverged: expected (action={ea:?}, escalated={eesc}), got (action={aa:?}, escalated={aesc})"
                    ),
                });
            }
        }
        (
            TraceEventKind::TurnFinished {
                final_node_id: ef,
                completed: ec,
                escalated: ee,
            },
            TraceEventKind::TurnFinished {
                final_node_id: af,
                completed: ac,
                escalated: ae,
            },
        ) => {
            if ef != af || ec != ac || ee != ae {
                mismatches.push(ReplayMismatch {
                    category: "turn_finished",
                    detail: format!(
                        "event #{idx} turn_finished diverged: expected (final={ef:?}, completed={ec}, escalated={ee}), got (final={af:?}, completed={ac}, escalated={ae})"
                    ),
                });
            }
        }
        _ => {
            mismatches.push(ReplayMismatch {
                category: "event_kind",
                detail: format!("event #{idx} kind mismatch: expected {exp:?}, got {act:?}"),
            });
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum JsonAtom {
    Str(String),
    Raw(String),
}

fn parse_flat_json_object(
    line: &str,
    line_no: usize,
) -> Result<BTreeMap<String, JsonAtom>, ReplayParseError> {
    let bytes = line.as_bytes();
    let mut pos = 0;
    skip_ws(bytes, &mut pos);
    if bytes.get(pos) != Some(&b'{') {
        return Err(ReplayParseError {
            line: line_no,
            message: "expected JSON object starting with '{'".to_string(),
        });
    }
    pos += 1;

    let mut map = BTreeMap::new();
    skip_ws(bytes, &mut pos);
    if bytes.get(pos) == Some(&b'}') {
        return Ok(map);
    }

    loop {
        skip_ws(bytes, &mut pos);
        let key = parse_json_string(line, &mut pos, line_no)?;
        skip_ws(bytes, &mut pos);
        if bytes.get(pos) != Some(&b':') {
            return Err(ReplayParseError {
                line: line_no,
                message: format!("expected ':' after key '{key}'"),
            });
        }
        pos += 1;
        skip_ws(bytes, &mut pos);

        let value = if bytes.get(pos) == Some(&b'"') {
            JsonAtom::Str(parse_json_string(line, &mut pos, line_no)?)
        } else {
            let start = pos;
            while pos < bytes.len()
                && bytes[pos] != b','
                && bytes[pos] != b'}'
                && !bytes[pos].is_ascii_whitespace()
            {
                pos += 1;
            }
            if pos == start {
                return Err(ReplayParseError {
                    line: line_no,
                    message: format!("missing value for key '{key}'"),
                });
            }
            JsonAtom::Raw(line[start..pos].to_string())
        };
        map.insert(key, value);

        skip_ws(bytes, &mut pos);
        match bytes.get(pos) {
            Some(&b',') => pos += 1,
            Some(&b'}') => {
                pos += 1;
                skip_ws(bytes, &mut pos);
                if pos != bytes.len() {
                    return Err(ReplayParseError {
                        line: line_no,
                        message: "unexpected trailing characters after '}'".to_string(),
                    });
                }
                break;
            }
            _ => {
                return Err(ReplayParseError {
                    line: line_no,
                    message: "expected ',' or '}' in JSON object".to_string(),
                });
            }
        }
    }

    Ok(map)
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
}

fn parse_json_string(
    line: &str,
    pos: &mut usize,
    line_no: usize,
) -> Result<String, ReplayParseError> {
    let bytes = line.as_bytes();
    if bytes.get(*pos) != Some(&b'"') {
        return Err(ReplayParseError {
            line: line_no,
            message: "expected '\"' for JSON string".to_string(),
        });
    }
    *pos += 1;
    let mut out = String::new();
    while *pos < bytes.len() {
        let ch = line[*pos..]
            .chars()
            .next()
            .ok_or_else(|| ReplayParseError {
                line: line_no,
                message: "unterminated JSON string".to_string(),
            })?;
        *pos += ch.len_utf8();
        match ch {
            '"' => return Ok(out),
            '\\' => {
                let esc = line[*pos..]
                    .chars()
                    .next()
                    .ok_or_else(|| ReplayParseError {
                        line: line_no,
                        message: "unterminated escape sequence".to_string(),
                    })?;
                *pos += esc.len_utf8();
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        if *pos + 4 > bytes.len() {
                            return Err(ReplayParseError {
                                line: line_no,
                                message: "truncated \\uXXXX escape".to_string(),
                            });
                        }
                        let hex = &line[*pos..*pos + 4];
                        *pos += 4;
                        let code = u32::from_str_radix(hex, 16).map_err(|_| ReplayParseError {
                            line: line_no,
                            message: format!("invalid unicode escape '\\u{hex}'"),
                        })?;
                        let decoded = char::from_u32(code).ok_or_else(|| ReplayParseError {
                            line: line_no,
                            message: format!("invalid unicode scalar 0x{hex}"),
                        })?;
                        out.push(decoded);
                    }
                    other => {
                        return Err(ReplayParseError {
                            line: line_no,
                            message: format!("unsupported JSON escape '\\{other}'"),
                        });
                    }
                }
            }
            c => out.push(c),
        }
    }
    Err(ReplayParseError {
        line: line_no,
        message: "unterminated JSON string".to_string(),
    })
}

fn get_str(
    map: &BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<String, ReplayParseError> {
    match map.get(key) {
        Some(JsonAtom::Str(s)) => Ok(s.clone()),
        _ => Err(ReplayParseError {
            line: line_no,
            message: format!("missing or non-string field '{key}'"),
        }),
    }
}

fn get_raw<'a>(
    map: &'a BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<&'a str, ReplayParseError> {
    match map.get(key) {
        Some(JsonAtom::Raw(s)) => Ok(s.as_str()),
        _ => Err(ReplayParseError {
            line: line_no,
            message: format!("missing or non-scalar field '{key}'"),
        }),
    }
}

fn get_bool(
    map: &BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<bool, ReplayParseError> {
    match get_raw(map, key, line_no)? {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(ReplayParseError {
            line: line_no,
            message: format!("invalid boolean '{other}' for '{key}'"),
        }),
    }
}

fn get_usize(
    map: &BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<usize, ReplayParseError> {
    get_raw(map, key, line_no)?
        .parse::<usize>()
        .map_err(|_| ReplayParseError {
            line: line_no,
            message: format!("invalid usize for '{key}'"),
        })
}

fn get_u32(
    map: &BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<u32, ReplayParseError> {
    get_raw(map, key, line_no)?
        .parse::<u32>()
        .map_err(|_| ReplayParseError {
            line: line_no,
            message: format!("invalid u32 for '{key}'"),
        })
}

fn get_u16(
    map: &BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<u16, ReplayParseError> {
    get_raw(map, key, line_no)?
        .parse::<u16>()
        .map_err(|_| ReplayParseError {
            line: line_no,
            message: format!("invalid u16 for '{key}'"),
        })
}

fn get_u8(
    map: &BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<u8, ReplayParseError> {
    get_raw(map, key, line_no)?
        .parse::<u8>()
        .map_err(|_| ReplayParseError {
            line: line_no,
            message: format!("invalid u8 for '{key}'"),
        })
}

fn get_f32(
    map: &BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<f32, ReplayParseError> {
    get_raw(map, key, line_no)?
        .parse::<f32>()
        .map_err(|_| ReplayParseError {
            line: line_no,
            message: format!("invalid f32 for '{key}'"),
        })
}

fn get_opt_u32(
    map: &BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<Option<u32>, ReplayParseError> {
    let raw = get_raw(map, key, line_no)?;
    if raw == "null" {
        Ok(None)
    } else {
        raw.parse::<u32>().map(Some).map_err(|_| ReplayParseError {
            line: line_no,
            message: format!("invalid optional u32 for '{key}'"),
        })
    }
}

fn get_opt_f32(
    map: &BTreeMap<String, JsonAtom>,
    key: &str,
    line_no: usize,
) -> Result<Option<f32>, ReplayParseError> {
    let raw = get_raw(map, key, line_no)?;
    if raw == "null" {
        Ok(None)
    } else {
        raw.parse::<f32>().map(Some).map_err(|_| ReplayParseError {
            line: line_no,
            message: format!("invalid optional f32 for '{key}'"),
        })
    }
}

fn parse_escape_action(raw: &str, line_no: usize) -> Result<EscapeAction, ReplayParseError> {
    match raw {
        "escalate_to_llm" => Ok(EscapeAction::EscalateToLlm),
        "abort" => Ok(EscapeAction::Abort),
        other => {
            if let Some(rest) = other.strip_prefix("fallback_node:") {
                let id = rest.parse::<u32>().map_err(|_| ReplayParseError {
                    line: line_no,
                    message: format!("invalid fallback node id in '{other}'"),
                })?;
                Ok(EscapeAction::FallbackNode(id))
            } else {
                Err(ReplayParseError {
                    line: line_no,
                    message: format!("unknown escape action '{other}'"),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_trace() -> ExecutionTrace {
        let mut trace = ExecutionTrace::new("ops-bundle");
        trace.push(TraceEventKind::LocalRoute {
            matched: true,
            target_node_id: Some(1),
            confidence: Some(0.9125),
            llm_tokens: 0,
        });
        trace.push(TraceEventKind::NodeExecuted {
            step_index: 0,
            node_id: 1,
            attempt: 0,
            shard_tokens: 36,
            prompt_tokens: 62,
            scoped_tool_count: 1,
            confidence: 0.95,
        });
        trace.push(TraceEventKind::ToolDispatched {
            step_index: 0,
            node_id: 1,
            tool_id: 1,
            succeeded: true,
            pruned_bytes: 512,
            pruned_tokens: 128,
            net_tokens_saved: 120,
        });
        trace.push(TraceEventKind::TurnFinished {
            final_node_id: Some(1),
            completed: true,
            escalated: false,
        });
        trace.budget.total_shard_tokens = 36;
        trace.budget.total_prompt_tokens = 62;
        trace.budget.total_pruned_bytes = 512;
        trace.budget.total_pruned_tokens = 128;
        trace.budget.total_retained_register_tokens = 8;
        trace.budget.net_pruning_tokens_saved = 120;
        trace
    }

    #[test]
    fn ndjson_round_trip_and_exact_replay_pass() {
        let trace = sample_trace();
        let ndjson = trace.to_json_lines();
        let parsed = parse_trace_ndjson(&ndjson).expect("parse ndjson");
        assert_eq!(parsed.bundle_name, "ops-bundle");
        assert_eq!(parsed.events.len(), 4);
        assert_eq!(parsed.budget, trace.budget);

        let verify = verify_trace_replay(&parsed, &trace, &ReplayConfig::default());
        assert!(verify.passed);
        assert!(verify.mismatches.is_empty());
    }

    #[test]
    fn replay_detects_routing_and_budget_regressions() {
        let baseline = sample_trace();
        let mut regressed = sample_trace();
        regressed.events[0].kind = TraceEventKind::LocalRoute {
            matched: true,
            target_node_id: Some(2),
            confidence: Some(0.88),
            llm_tokens: 0,
        };
        regressed.budget.total_shard_tokens = 50;

        let verify = verify_trace_replay(&baseline, &regressed, &ReplayConfig::default());
        assert!(!verify.passed);
        assert!(verify.mismatches.iter().any(|m| m.category == "routing"));
        assert!(verify.mismatches.iter().any(|m| m.category == "budget"));
    }
}
