use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use crate::manifest::{
    ConditionSpec, EscapeActionSpec, NodeSpec, SkillManifest, TargetSpec, TransitionSpec,
};
use crate::CompileConfig;

/// Severity level for a static validation diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
}

impl fmt::Display for DiagnosticSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Error => f.write_str("ERROR"),
            Self::Warning => f.write_str("WARN"),
        }
    }
}

/// Machine-readable diagnostic code for static compiler checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticCode {
    EmptySkillField,
    EmptyManifestSection,
    DuplicateShardId,
    DuplicateToolName,
    DuplicateNodeId,
    EmptyShardPrompt,
    ShardTokenBudgetOutOfRange,
    EmptyToolSchema,
    TooManyToolsOnNode,
    DuplicateToolOnNode,
    InvalidRegisterName,
    DuplicateRegisterOnNode,
    UnknownEntryNode,
    UnknownShardReference,
    UnknownToolReference,
    UnknownTransitionTarget,
    UnknownFallbackNode,
    UnknownTriggerTarget,
    UnknownTriggerScope,
    EmptyTriggerPhrase,
    InvalidConfidenceThreshold,
    InvalidTransitionCondition,
    DuplicateTransitionPriority,
    UnreachableNode,
    UnboundedCycle,
    CycleWarning,
    UnusedShard,
    UnusedTool,
    NoTriggersDefined,
}

/// A single line-numbered diagnostic emitted by the static validator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationDiagnostic {
    pub severity: DiagnosticSeverity,
    pub code: DiagnosticCode,
    pub line: usize,
    pub subject: String,
    pub message: String,
}

impl ValidationDiagnostic {
    fn error(
        code: DiagnosticCode,
        line: usize,
        subject: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: DiagnosticSeverity::Error,
            code,
            line,
            subject: subject.into(),
            message: message.into(),
        }
    }

    fn warning(
        code: DiagnosticCode,
        line: usize,
        subject: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: DiagnosticSeverity::Warning,
            code,
            line,
            subject: subject.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ValidationDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{}] line {} ({}): {}",
            self.severity, self.line, self.subject, self.message
        )
    }
}

/// Complete static validation report for a [`SkillManifest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationReport {
    pub diagnostics: Vec<ValidationDiagnostic>,
    pub reachable_nodes: BTreeSet<String>,
    pub cycle_nodes: BTreeSet<String>,
}

impl ValidationReport {
    /// Returns an iterator over all error-level diagnostics.
    pub fn errors(&self) -> impl Iterator<Item = &ValidationDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
    }

    /// Returns an iterator over all warning-level diagnostics.
    pub fn warnings(&self) -> impl Iterator<Item = &ValidationDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Warning)
    }

    /// Returns `true` if the report contains at least one error.
    pub fn has_errors(&self) -> bool {
        self.errors().next().is_some()
    }

    /// Returns the number of error-level diagnostics.
    pub fn error_count(&self) -> usize {
        self.errors().count()
    }

    /// Returns the number of warning-level diagnostics.
    pub fn warning_count(&self) -> usize {
        self.warnings().count()
    }

    /// Converts this report into `Ok(self)` when error-free, or `Err(ValidationError)`.
    pub fn into_result(self) -> Result<Self, ValidationError> {
        if self.has_errors() {
            Err(ValidationError { report: self })
        } else {
            Ok(self)
        }
    }
}

/// Error returned by [`validate_manifest_strict`] when one or more invariants fail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    pub report: ValidationReport,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "manifest validation failed with {} error(s) and {} warning(s):",
            self.report.error_count(),
            self.report.warning_count()
        )?;
        for diag in &self.report.diagnostics {
            writeln!(f, "  {diag}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ValidationError {}

/// Runs all static compile-time checks against `manifest` under `config` and returns
/// every error and warning without short-circuiting on the first violation.
pub fn validate_manifest(manifest: &SkillManifest, config: &CompileConfig) -> ValidationReport {
    let mut diagnostics = Vec::new();

    validate_skill_meta(manifest, &mut diagnostics);
    let shard_map = validate_shards(manifest, config, &mut diagnostics);
    let tool_map = validate_tools(manifest, &mut diagnostics);
    let node_map = validate_nodes(manifest, config, &shard_map, &tool_map, &mut diagnostics);
    validate_triggers(manifest, &node_map, &mut diagnostics);

    let reachable_nodes = check_reachability(manifest, &node_map, &mut diagnostics);
    let cycle_nodes = check_cycles(&node_map, &mut diagnostics);
    check_unused_definitions(manifest, &mut diagnostics);

    ValidationReport {
        diagnostics,
        reachable_nodes,
        cycle_nodes,
    }
}

/// Validates `manifest` under `config` and returns `Err(ValidationError)` if any
/// error-level diagnostic was emitted.
pub fn validate_manifest_strict(
    manifest: &SkillManifest,
    config: &CompileConfig,
) -> Result<ValidationReport, ValidationError> {
    validate_manifest(manifest, config).into_result()
}

fn validate_skill_meta(manifest: &SkillManifest, diagnostics: &mut Vec<ValidationDiagnostic>) {
    let meta = &manifest.skill;
    if meta.name.trim().is_empty() {
        diagnostics.push(ValidationDiagnostic::error(
            DiagnosticCode::EmptySkillField,
            meta.line,
            "skill",
            "`skill.name` must not be empty",
        ));
    }
    if meta.version.trim().is_empty() {
        diagnostics.push(ValidationDiagnostic::error(
            DiagnosticCode::EmptySkillField,
            meta.line,
            "skill",
            "`skill.version` must not be empty",
        ));
    }
    if meta.entry_node.trim().is_empty() {
        diagnostics.push(ValidationDiagnostic::error(
            DiagnosticCode::EmptySkillField,
            meta.line,
            "skill",
            "`skill.entry_node` must not be empty",
        ));
    }
    if manifest.shards.is_empty() {
        diagnostics.push(ValidationDiagnostic::error(
            DiagnosticCode::EmptyManifestSection,
            meta.line,
            "shards",
            "manifest must define at least one [[shards]] entry",
        ));
    }
    if manifest.nodes.is_empty() {
        diagnostics.push(ValidationDiagnostic::error(
            DiagnosticCode::EmptyManifestSection,
            meta.line,
            "nodes",
            "manifest must define at least one [[nodes]] entry",
        ));
    }
}

fn validate_shards<'a>(
    manifest: &'a SkillManifest,
    config: &CompileConfig,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) -> BTreeMap<&'a str, usize> {
    let mut shard_map: BTreeMap<&'a str, usize> = BTreeMap::new();

    for shard in &manifest.shards {
        let subject = format!("shard `{}`", shard.id);
        if shard.id.trim().is_empty() {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::EmptySkillField,
                shard.line,
                "shard",
                "shard `id` must not be empty",
            ));
        } else if let Some(&prev_line) = shard_map.get(shard.id.as_str()) {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::DuplicateShardId,
                shard.line,
                subject.clone(),
                format!(
                    "duplicate shard id `{}` (first defined on line {prev_line})",
                    shard.id
                ),
            ));
        } else {
            shard_map.insert(shard.id.as_str(), shard.line);
        }

        if shard.prompt.trim().is_empty() {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::EmptyShardPrompt,
                shard.line,
                subject.clone(),
                "shard `prompt` must not be empty",
            ));
        }

        let min_tokens = if shard.minimal_guard {
            1
        } else {
            config.min_shard_tokens
        };
        let max_tokens = config.max_shard_tokens;
        if shard.token_count < min_tokens || shard.token_count > max_tokens {
            let kind = if shard.minimal_guard {
                "minimal_guard shard"
            } else {
                "standard shard"
            };
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::ShardTokenBudgetOutOfRange,
                shard.line,
                subject,
                format!(
                    "{kind} token count {} is outside allowed budget {}..={} tokens",
                    shard.token_count, min_tokens, max_tokens
                ),
            ));
        }
    }

    shard_map
}

fn validate_tools<'a>(
    manifest: &'a SkillManifest,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) -> BTreeMap<&'a str, usize> {
    let mut tool_map: BTreeMap<&'a str, usize> = BTreeMap::new();

    for tool in &manifest.tools {
        let subject = format!("tool `{}`", tool.name);
        if tool.name.trim().is_empty() {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::EmptySkillField,
                tool.line,
                "tool",
                "tool `name` must not be empty",
            ));
        } else if let Some(&prev_line) = tool_map.get(tool.name.as_str()) {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::DuplicateToolName,
                tool.line,
                subject.clone(),
                format!(
                    "duplicate tool name `{}` (first defined on line {prev_line})",
                    tool.name
                ),
            ));
        } else {
            tool_map.insert(tool.name.as_str(), tool.line);
        }

        if tool.schema.trim().is_empty() {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::EmptyToolSchema,
                tool.line,
                subject,
                "tool `schema` must not be empty",
            ));
        }
    }

    tool_map
}

fn validate_nodes<'a>(
    manifest: &'a SkillManifest,
    config: &CompileConfig,
    shard_map: &BTreeMap<&'a str, usize>,
    tool_map: &BTreeMap<&'a str, usize>,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) -> BTreeMap<&'a str, &'a NodeSpec> {
    let mut node_map: BTreeMap<&'a str, &'a NodeSpec> = BTreeMap::new();

    for node in &manifest.nodes {
        let subject = format!("node `{}`", node.id);
        if node.id.trim().is_empty() {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::EmptySkillField,
                node.line,
                "node",
                "node `id` must not be empty",
            ));
        } else if let Some(prev) = node_map.get(node.id.as_str()) {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::DuplicateNodeId,
                node.line,
                subject,
                format!(
                    "duplicate node id `{}` (first defined on line {})",
                    node.id, prev.line
                ),
            ));
        } else {
            node_map.insert(node.id.as_str(), node);
        }
    }

    if !manifest.skill.entry_node.trim().is_empty()
        && !node_map.contains_key(manifest.skill.entry_node.as_str())
    {
        diagnostics.push(ValidationDiagnostic::error(
            DiagnosticCode::UnknownEntryNode,
            manifest.skill.line,
            "skill",
            format!(
                "`skill.entry_node` references unknown node `{}`",
                manifest.skill.entry_node
            ),
        ));
    }

    for node in &manifest.nodes {
        let subject = format!("node `{}`", node.id);

        if !shard_map.contains_key(node.shard.as_str()) {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::UnknownShardReference,
                node.line,
                subject.clone(),
                format!("references unknown shard `{}`", node.shard),
            ));
        }

        if node.tools.len() > config.max_tools_per_node {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::TooManyToolsOnNode,
                node.line,
                subject.clone(),
                format!(
                    "declares {} tools, exceeding SPEC limit of {} tools per node",
                    node.tools.len(),
                    config.max_tools_per_node
                ),
            ));
        }

        let mut seen_tools = BTreeSet::new();
        for tool_name in &node.tools {
            if !seen_tools.insert(tool_name.as_str()) {
                diagnostics.push(ValidationDiagnostic::error(
                    DiagnosticCode::DuplicateToolOnNode,
                    node.line,
                    subject.clone(),
                    format!("lists duplicate tool `{tool_name}`"),
                ));
            }
            if !tool_map.contains_key(tool_name.as_str()) {
                diagnostics.push(ValidationDiagnostic::error(
                    DiagnosticCode::UnknownToolReference,
                    node.line,
                    subject.clone(),
                    format!("references unknown tool `{tool_name}`"),
                ));
            }
        }

        validate_register_list(
            &node.register_reads,
            "register_reads",
            node.line,
            &subject,
            diagnostics,
        );
        validate_register_list(
            &node.register_writes,
            "register_writes",
            node.line,
            &subject,
            diagnostics,
        );

        let min_conf = node.escape_policy.min_confidence;
        if !min_conf.is_finite() || !(0.0..=1.0).contains(&min_conf) {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::InvalidConfidenceThreshold,
                node.line,
                subject.clone(),
                format!(
                    "escape_policy `min_confidence` ({min_conf}) must be finite and within 0.0..=1.0"
                ),
            ));
        }

        if let EscapeActionSpec::FallbackNode(target) = &node.escape_policy.action {
            if !node_map.contains_key(target.as_str()) {
                diagnostics.push(ValidationDiagnostic::error(
                    DiagnosticCode::UnknownFallbackNode,
                    node.line,
                    subject.clone(),
                    format!("escape_policy fallback references unknown node `{target}`"),
                ));
            }
        }

        validate_transitions(node, &node_map, diagnostics);
    }

    node_map
}

fn validate_register_list(
    registers: &[String],
    field_name: &str,
    line: usize,
    subject: &str,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) {
    let mut seen = BTreeSet::new();
    for reg in registers {
        if reg.trim().is_empty() {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::InvalidRegisterName,
                line,
                subject,
                format!("`{field_name}` contains an empty register name"),
            ));
        } else if !seen.insert(reg.as_str()) {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::DuplicateRegisterOnNode,
                line,
                subject,
                format!("`{field_name}` contains duplicate register `{reg}`"),
            ));
        }
    }
}

fn validate_transitions(
    node: &NodeSpec,
    node_map: &BTreeMap<&str, &NodeSpec>,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) {
    let subject = format!("node `{}`", node.id);
    let mut seen_priorities = BTreeMap::new();

    for tr in &node.transitions {
        if let Some(&prev_line) = seen_priorities.get(&tr.priority) {
            diagnostics.push(ValidationDiagnostic::warning(
                DiagnosticCode::DuplicateTransitionPriority,
                tr.line,
                subject.clone(),
                format!(
                    "transition shares priority {} with earlier transition on line {}; ordering may be ambiguous",
                    tr.priority, prev_line
                ),
            ));
        } else {
            seen_priorities.insert(tr.priority, tr.line);
        }

        match &tr.condition {
            ConditionSpec::MatchOutput(pattern) if pattern.trim().is_empty() => {
                diagnostics.push(ValidationDiagnostic::error(
                    DiagnosticCode::InvalidTransitionCondition,
                    tr.line,
                    subject.clone(),
                    "`match_output` transition condition must not be empty",
                ));
            }
            ConditionSpec::ConfidenceBelow(threshold)
                if !threshold.is_finite() || !(0.0..=1.0).contains(threshold) =>
            {
                diagnostics.push(ValidationDiagnostic::error(
                    DiagnosticCode::InvalidConfidenceThreshold,
                    tr.line,
                    subject.clone(),
                    format!(
                        "`confidence_below` threshold ({threshold}) must be finite and within 0.0..=1.0"
                    ),
                ));
            }
            _ => {}
        }

        if let TargetSpec::Node(target) = &tr.target {
            if !node_map.contains_key(target.as_str()) {
                diagnostics.push(ValidationDiagnostic::error(
                    DiagnosticCode::UnknownTransitionTarget,
                    tr.line,
                    subject.clone(),
                    format!("transition references unknown target node `{target}`"),
                ));
            }
        }
    }
}

fn validate_triggers(
    manifest: &SkillManifest,
    node_map: &BTreeMap<&str, &NodeSpec>,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) {
    if manifest.triggers.is_empty() {
        diagnostics.push(ValidationDiagnostic::warning(
            DiagnosticCode::NoTriggersDefined,
            manifest.skill.line,
            "triggers",
            "skill declares no [[triggers]]; it will not be reachable via local vector routing",
        ));
        return;
    }

    for (idx, trigger) in manifest.triggers.iter().enumerate() {
        let subject = format!("trigger #{}", idx + 1);
        if trigger.phrase.trim().is_empty() {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::EmptyTriggerPhrase,
                trigger.line,
                subject.clone(),
                "trigger `phrase` must not be empty",
            ));
        }
        if !node_map.contains_key(trigger.target_node.as_str()) {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::UnknownTriggerTarget,
                trigger.line,
                subject.clone(),
                format!(
                    "trigger references unknown `target_node` `{}`",
                    trigger.target_node
                ),
            ));
        }
        if let Some(scope) = &trigger.scope_node {
            if !node_map.contains_key(scope.as_str()) {
                diagnostics.push(ValidationDiagnostic::error(
                    DiagnosticCode::UnknownTriggerScope,
                    trigger.line,
                    subject.clone(),
                    format!("trigger references unknown `scope_node` `{scope}`"),
                ));
            }
        }
        if !trigger.min_confidence.is_finite() || !(0.0..=1.0).contains(&trigger.min_confidence) {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::InvalidConfidenceThreshold,
                trigger.line,
                subject,
                format!(
                    "trigger `min_confidence` ({}) must be finite and within 0.0..=1.0",
                    trigger.min_confidence
                ),
            ));
        }
    }
}

fn check_reachability(
    manifest: &SkillManifest,
    node_map: &BTreeMap<&str, &NodeSpec>,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();

    if node_map.contains_key(manifest.skill.entry_node.as_str())
        && visited.insert(manifest.skill.entry_node.clone())
    {
        queue.push_back(manifest.skill.entry_node.as_str());
    }

    for trigger in &manifest.triggers {
        if node_map.contains_key(trigger.target_node.as_str())
            && visited.insert(trigger.target_node.clone())
        {
            queue.push_back(trigger.target_node.as_str());
        }
    }

    while let Some(current_id) = queue.pop_front() {
        let Some(node) = node_map.get(current_id) else {
            continue;
        };
        for tr in &node.transitions {
            if let TargetSpec::Node(next_id) = &tr.target {
                if node_map.contains_key(next_id.as_str()) && visited.insert(next_id.clone()) {
                    queue.push_back(next_id.as_str());
                }
            }
        }
        if let EscapeActionSpec::FallbackNode(fallback_id) = &node.escape_policy.action {
            if node_map.contains_key(fallback_id.as_str()) && visited.insert(fallback_id.clone()) {
                queue.push_back(fallback_id.as_str());
            }
        }
    }

    let mut reported_unreachable = BTreeSet::new();
    for node in &manifest.nodes {
        if !node.id.trim().is_empty()
            && !visited.contains(&node.id)
            && reported_unreachable.insert(node.id.as_str())
        {
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::UnreachableNode,
                node.line,
                format!("node `{}`", node.id),
                format!(
                    "node `{}` is unreachable from `skill.entry_node` (`{}`) or any [[triggers]] target",
                    node.id, manifest.skill.entry_node
                ),
            ));
        }
    }

    visited
}

fn check_cycles(
    node_map: &BTreeMap<&str, &NodeSpec>,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) -> BTreeSet<String> {
    let node_ids: Vec<&str> = node_map.keys().copied().collect();
    let id_to_idx: BTreeMap<&str, usize> = node_ids
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i))
        .collect();

    let n = node_ids.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut rev_transition_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut direct_exit = vec![false; n];
    let mut unconditional_next: Vec<Option<usize>> = vec![None; n];

    for (u, &id) in node_ids.iter().enumerate() {
        let node = node_map[id];

        if node.transitions.is_empty() {
            direct_exit[u] =
                !matches!(node.escape_policy.action, EscapeActionSpec::FallbackNode(_));
        }

        let best_tr: Option<&TransitionSpec> = node.transitions.iter().min_by_key(|t| t.priority);
        if let Some(tr) = best_tr {
            if matches!(tr.condition, ConditionSpec::Always) {
                if let TargetSpec::Node(target) = &tr.target {
                    if let Some(&v) = id_to_idx.get(target.as_str()) {
                        unconditional_next[u] = Some(v);
                    }
                }
            }
        }

        let mut seen_neighbors = BTreeSet::new();
        for tr in &node.transitions {
            match &tr.target {
                TargetSpec::Terminal | TargetSpec::EscapeHatch => {
                    direct_exit[u] = true;
                }
                TargetSpec::Node(target) => {
                    if let Some(&v) = id_to_idx.get(target.as_str()) {
                        if seen_neighbors.insert(v) {
                            adj[u].push(v);
                        }
                        rev_transition_adj[v].push(u);
                    }
                }
            }
        }

        if let EscapeActionSpec::FallbackNode(target) = &node.escape_policy.action {
            if let Some(&v) = id_to_idx.get(target.as_str()) {
                if seen_neighbors.insert(v) {
                    adj[u].push(v);
                }
            }
        }
    }

    let mut can_terminate = vec![false; n];
    let mut queue = VecDeque::new();
    for (u, &has_exit) in direct_exit.iter().enumerate() {
        if has_exit {
            can_terminate[u] = true;
            queue.push_back(u);
        }
    }
    while let Some(v) = queue.pop_front() {
        for &u in &rev_transition_adj[v] {
            if !can_terminate[u] {
                can_terminate[u] = true;
                queue.push_back(u);
            }
        }
    }

    let unconditional_cycle_nodes = find_functional_cycle_nodes(&unconditional_next);
    let sccs = tarjan_scc(n, &adj);
    let mut cycle_nodes = BTreeSet::new();

    for mut scc in sccs {
        let is_cycle = scc.len() > 1 || (scc.len() == 1 && adj[scc[0]].contains(&scc[0]));
        if !is_cycle {
            continue;
        }
        scc.sort_unstable();

        let member_names: Vec<&str> = scc.iter().map(|&idx| node_ids[idx]).collect();
        for &name in &member_names {
            cycle_nodes.insert(name.to_owned());
        }

        let first_node = node_map[member_names[0]];
        let cycle_desc = member_names.join(" -> ");
        let has_unconditional_trap = scc.iter().any(|&idx| unconditional_cycle_nodes[idx]);
        let has_terminating_exit = scc.iter().any(|&idx| can_terminate[idx]);

        if !has_terminating_exit || has_unconditional_trap {
            let reason = if has_unconditional_trap {
                "contains an unconditional highest-priority `always` cycle that prevents termination"
            } else {
                "has no transition path to `terminal` or `escape_hatch`"
            };
            diagnostics.push(ValidationDiagnostic::error(
                DiagnosticCode::UnboundedCycle,
                first_node.line,
                format!("cycle [{cycle_desc}]"),
                format!("unbounded cycle detected among [{cycle_desc}]: {reason}"),
            ));
        } else {
            diagnostics.push(ValidationDiagnostic::warning(
                DiagnosticCode::CycleWarning,
                first_node.line,
                format!("cycle [{cycle_desc}]"),
                format!(
                    "conditional cycle detected among [{cycle_desc}]; ensure runtime retry/escape bounds guard termination"
                ),
            ));
        }
    }

    cycle_nodes
}

fn find_functional_cycle_nodes(next: &[Option<usize>]) -> Vec<bool> {
    let n = next.len();
    let mut state = vec![0u8; n];
    let mut in_cycle = vec![false; n];

    for start in 0..n {
        if state[start] != 0 {
            continue;
        }
        let mut path = Vec::new();
        let mut curr = Some(start);
        while let Some(u) = curr {
            if state[u] == 1 {
                if let Some(pos) = path.iter().position(|&x| x == u) {
                    for &member in &path[pos..] {
                        in_cycle[member] = true;
                    }
                }
                break;
            }
            if state[u] == 2 {
                break;
            }
            state[u] = 1;
            path.push(u);
            curr = next[u];
        }
        for u in path {
            state[u] = 2;
        }
    }

    in_cycle
}

fn tarjan_scc(n: usize, adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct TarjanState<'a> {
        adj: &'a [Vec<usize>],
        index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        sccs: Vec<Vec<usize>>,
    }

    impl TarjanState<'_> {
        fn strongconnect(&mut self, v: usize) {
            self.indices[v] = Some(self.index);
            self.lowlink[v] = self.index;
            self.index += 1;
            self.stack.push(v);
            self.on_stack[v] = true;

            for &w in &self.adj[v] {
                if self.indices[w].is_none() {
                    self.strongconnect(w);
                    self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]);
                } else if self.on_stack[w] {
                    self.lowlink[v] = self.lowlink[v].min(self.indices[w].unwrap_or(usize::MAX));
                }
            }

            if Some(self.lowlink[v]) == self.indices[v] {
                let mut component = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    component.push(w);
                    if w == v {
                        break;
                    }
                }
                self.sccs.push(component);
            }
        }
    }

    let mut state = TarjanState {
        adj,
        index: 0,
        indices: vec![None; n],
        lowlink: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        sccs: Vec::new(),
    };

    for v in 0..n {
        if state.indices[v].is_none() {
            state.strongconnect(v);
        }
    }

    state.sccs
}

fn check_unused_definitions(manifest: &SkillManifest, diagnostics: &mut Vec<ValidationDiagnostic>) {
    let used_shards: BTreeSet<&str> = manifest.nodes.iter().map(|n| n.shard.as_str()).collect();
    let used_tools: BTreeSet<&str> = manifest
        .nodes
        .iter()
        .flat_map(|n| n.tools.iter().map(String::as_str))
        .collect();

    for shard in &manifest.shards {
        if !shard.id.trim().is_empty() && !used_shards.contains(shard.id.as_str()) {
            diagnostics.push(ValidationDiagnostic::warning(
                DiagnosticCode::UnusedShard,
                shard.line,
                format!("shard `{}`", shard.id),
                format!("shard `{}` is never referenced by any node", shard.id),
            ));
        }
    }

    for tool in &manifest.tools {
        if !tool.name.trim().is_empty() && !used_tools.contains(tool.name.as_str()) {
            diagnostics.push(ValidationDiagnostic::warning(
                DiagnosticCode::UnusedTool,
                tool.line,
                format!("tool `{}`", tool.name),
                format!("tool `{}` is never referenced by any node", tool.name),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::parse_manifest;

    fn valid_manifest_source() -> &'static str {
        r#"
[skill]
name = "billing-refund"
version = "1.0.0"
entry_node = "lookup_order"

[[triggers]]
phrase = "refund my order"
target_node = "lookup_order"
min_confidence = 0.80
priority = 1

[[shards]]
id = "lookup_prompt"
tokens = 42
prompt = "Look up the order status using order_lookup and store the verified order_id and status."

[[shards]]
id = "issue_prompt"
tokens = 50
prompt = "Issue the refund for the verified order_id using issue_refund and confirm the refund receipt."

[[tools]]
name = "order_lookup"
side_effect = "read_only"
schema = '{"type":"object","properties":{"order_id":{"type":"string"}}}'

[[tools]]
name = "issue_refund"
side_effect = "state_mutating"
schema = '{"type":"object","properties":{"order_id":{"type":"string"}}}'

[[nodes]]
id = "lookup_order"
shard = "lookup_prompt"
tools = ["order_lookup"]
register_writes = ["order_id", "status"]
max_retries = 1
min_confidence = 0.75
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:issue_refund_node"

[[nodes.transitions]]
priority = 2
condition = "tool_failure"
target = "escape_hatch"

[[nodes]]
id = "issue_refund_node"
shard = "issue_prompt"
tools = ["issue_refund"]
register_reads = ["order_id"]
register_writes = ["refund_id"]

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"
"#
    }

    #[test]
    fn valid_manifest_passes_with_zero_diagnostics() {
        let manifest = parse_manifest(valid_manifest_source()).expect("parse valid manifest");
        let report = validate_manifest_strict(&manifest, &CompileConfig::default())
            .expect("valid manifest should pass");
        assert_eq!(report.error_count(), 0);
        assert_eq!(report.warning_count(), 0);
        assert_eq!(report.reachable_nodes.len(), 2);
        assert!(report.cycle_nodes.is_empty());
    }

    #[test]
    fn rejects_shard_token_budget_violations_and_allows_minimal_guard() {
        let src = r#"
[skill]
name = "budget-test"
version = "0.1.0"
entry_node = "guard"

[[triggers]]
phrase = "check guard"
target_node = "guard"

[[shards]]
id = "guard_ok"
minimal_guard = true
tokens = 8
prompt = "Confirm safety before continuing."

[[shards]]
id = "too_short"
tokens = 12
prompt = "Too short for a standard shard."

[[shards]]
id = "too_long"
tokens = 95
prompt = "Way too long for a standard micro-prompt shard exceeding eighty tokens."

[[nodes]]
id = "guard"
shard = "guard_ok"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "node:short_node"

[[nodes]]
id = "short_node"
shard = "too_short"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "node:long_node"

[[nodes]]
id = "long_node"
shard = "too_long"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;
        let manifest = parse_manifest(src).expect("parse");
        let report = validate_manifest(&manifest, &CompileConfig::default());
        let budget_errors: Vec<_> = report
            .errors()
            .filter(|d| d.code == DiagnosticCode::ShardTokenBudgetOutOfRange)
            .collect();
        assert_eq!(budget_errors.len(), 2);
        assert!(budget_errors
            .iter()
            .any(|d| d.subject.contains("too_short")));
        assert!(budget_errors.iter().any(|d| d.subject.contains("too_long")));
    }

    #[test]
    fn rejects_more_than_three_tools_and_unknown_references() {
        let src = r#"
[skill]
name = "tools-test"
version = "0.1.0"
entry_node = "start"

[[triggers]]
phrase = "run tool"
target_node = "missing_target"
scope_node = "missing_scope"

[[shards]]
id = "s1"
tokens = 40
prompt = "Execute the scoped tool safely and return structured output."

[[tools]]
name = "t1"
schema = '{}'
[[tools]]
name = "t2"
schema = '{}'
[[tools]]
name = "t3"
schema = '{}'
[[tools]]
name = "t4"
schema = '{}'

[[nodes]]
id = "start"
shard = "missing_shard"
tools = ["t1", "t2", "t3", "t4", "t1", "missing_tool"]
escape_action = "fallback_node:missing_fallback"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:missing_next"
"#;
        let manifest = parse_manifest(src).expect("parse");
        let report = validate_manifest(&manifest, &CompileConfig::default());
        let codes: BTreeSet<DiagnosticCode> = report.errors().map(|d| d.code).collect();

        assert!(codes.contains(&DiagnosticCode::TooManyToolsOnNode));
        assert!(codes.contains(&DiagnosticCode::DuplicateToolOnNode));
        assert!(codes.contains(&DiagnosticCode::UnknownToolReference));
        assert!(codes.contains(&DiagnosticCode::UnknownShardReference));
        assert!(codes.contains(&DiagnosticCode::UnknownTransitionTarget));
        assert!(codes.contains(&DiagnosticCode::UnknownFallbackNode));
        assert!(codes.contains(&DiagnosticCode::UnknownTriggerTarget));
        assert!(codes.contains(&DiagnosticCode::UnknownTriggerScope));
    }

    #[test]
    fn detects_unreachable_nodes() {
        let src = r#"
[skill]
name = "reachability-test"
version = "0.1.0"
entry_node = "entry"

[[triggers]]
phrase = "start flow"
target_node = "entry"

[[shards]]
id = "s1"
tokens = 35
prompt = "Run the entry step and terminate cleanly when finished."

[[nodes]]
id = "entry"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"

[[nodes]]
id = "orphan"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;
        let manifest = parse_manifest(src).expect("parse");
        let report = validate_manifest(&manifest, &CompileConfig::default());
        assert_eq!(report.error_count(), 1);
        let err = report.errors().next().expect("unreachable error");
        assert_eq!(err.code, DiagnosticCode::UnreachableNode);
        assert!(err.subject.contains("orphan"));
        assert!(report.reachable_nodes.contains("entry"));
        assert!(!report.reachable_nodes.contains("orphan"));
    }

    #[test]
    fn rejects_unbounded_cycles_and_warns_on_conditional_cycles() {
        let unbounded_src = r#"
[skill]
name = "unbounded-cycle"
version = "0.1.0"
entry_node = "a"

[[triggers]]
phrase = "loop forever"
target_node = "a"

[[shards]]
id = "s1"
tokens = 40
prompt = "Step A transitions unconditionally into Step B forever."

[[nodes]]
id = "a"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:b"

[[nodes]]
id = "b"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:a"
"#;
        let unbounded = parse_manifest(unbounded_src).expect("parse unbounded");
        let report = validate_manifest(&unbounded, &CompileConfig::default());
        assert!(report
            .errors()
            .any(|d| d.code == DiagnosticCode::UnboundedCycle));
        assert!(report.cycle_nodes.contains("a"));
        assert!(report.cycle_nodes.contains("b"));

        let conditional_src = r#"
[skill]
name = "retry-cycle"
version = "0.1.0"
entry_node = "attempt"

[[triggers]]
phrase = "retry operation"
target_node = "attempt"

[[shards]]
id = "s1"
tokens = 40
prompt = "Attempt the operation and retry on failure until it succeeds."

[[nodes]]
id = "attempt"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"
[[nodes.transitions]]
priority = 2
condition = "tool_failure"
target = "node:attempt"
"#;
        let conditional = parse_manifest(conditional_src).expect("parse conditional");
        let cond_report = validate_manifest_strict(&conditional, &CompileConfig::default())
            .expect("conditional cycle should warn, not error");
        assert_eq!(cond_report.error_count(), 0);
        assert!(cond_report
            .warnings()
            .any(|d| d.code == DiagnosticCode::CycleWarning));
        assert!(cond_report.cycle_nodes.contains("attempt"));
    }

    #[test]
    fn rejects_unconditional_always_cycle_even_with_lower_priority_exit() {
        let src = r#"
[skill]
name = "always-trap"
version = "0.1.0"
entry_node = "a"

[[triggers]]
phrase = "trap"
target_node = "a"

[[shards]]
id = "s1"
tokens = 40
prompt = "Always jump to B at priority 1, starving the priority 2 terminal exit."

[[nodes]]
id = "a"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "node:b"
[[nodes.transitions]]
priority = 2
condition = "tool_success"
target = "terminal"

[[nodes]]
id = "b"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "node:a"
"#;
        let manifest = parse_manifest(src).expect("parse");
        let report = validate_manifest(&manifest, &CompileConfig::default());
        assert!(report
            .errors()
            .any(|d| d.code == DiagnosticCode::UnboundedCycle));
    }

    #[test]
    fn detects_duplicate_ids_and_warns_on_unused_definitions() {
        let src = r#"
[skill]
name = "dup-test"
version = "0.1.0"
entry_node = "n1"

[[shards]]
id = "s1"
tokens = 40
prompt = "Primary shard for node one."

[[shards]]
id = "s1"
tokens = 40
prompt = "Duplicate shard id."

[[shards]]
id = "unused_shard"
tokens = 40
prompt = "Unused shard that no node references."

[[tools]]
name = "unused_tool"
schema = '{}'

[[nodes]]
id = "n1"
shard = "s1"
register_reads = ["x", "x"]
[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"
[[nodes.transitions]]
priority = 1
condition = "tool_failure"
target = "escape_hatch"
"#;
        let manifest = parse_manifest(src).expect("parse");
        let report = validate_manifest(&manifest, &CompileConfig::default());
        let err_codes: BTreeSet<_> = report.errors().map(|d| d.code).collect();
        let warn_codes: BTreeSet<_> = report.warnings().map(|d| d.code).collect();

        assert!(err_codes.contains(&DiagnosticCode::DuplicateShardId));
        assert!(err_codes.contains(&DiagnosticCode::DuplicateRegisterOnNode));
        assert!(warn_codes.contains(&DiagnosticCode::UnusedShard));
        assert!(warn_codes.contains(&DiagnosticCode::UnusedTool));
        assert!(warn_codes.contains(&DiagnosticCode::NoTriggersDefined));
        assert!(warn_codes.contains(&DiagnosticCode::DuplicateTransitionPriority));
    }
}
