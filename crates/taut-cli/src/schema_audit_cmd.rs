use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, MAX_TOOLS_PER_NODE};
use taut_runtime::{idle_context_overhead, parse_side_effect_class};

const SCHEMA_AUDIT_USAGE: &str = "\
USAGE:
    taut schema-audit <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --max-schema-bytes <N>         Maximum allowed compact_schema size per tool in bytes (default: 512)
    --max-properties <N>           Maximum allowed parameter properties per tool schema
    --max-tools-per-node <N>       Maximum allowed scoped tools per graph node (default: 3)
    --require-required-fields      Fail if a tool schema with properties omits a non-empty \"required\" array
    --forbid-side-effect <CLASS>   Fail if any tool declares the specified side-effect class (repeatable)
    --strict                       Treat warnings (naming alignment, orphan tools, irreversible retries) as errors
    --json                         Emit machine-readable JSON schema audit report
    -h, --help                     Print help information";

const DEFAULT_MAX_SCHEMA_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Severity {
    Error,
    Warning,
}

impl Severity {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone)]
struct AuditFinding {
    severity: Severity,
    code: &'static str,
    subject: String,
    message: String,
}

#[derive(Debug, Clone)]
struct ToolAuditEntry {
    tool_id: u32,
    name: String,
    side_effect: String,
    schema_bytes: usize,
    property_count: usize,
    required_count: usize,
    referenced_by_nodes: Vec<u32>,
    valid_schema: bool,
}

#[derive(Debug, Clone)]
struct SchemaAuditReport {
    bundle_name: String,
    bundle_version: String,
    total_tools: usize,
    total_nodes: usize,
    total_schema_bytes: usize,
    max_schema_bytes_observed: usize,
    max_tools_per_node_observed: usize,
    side_effect_counts: BTreeMap<String, usize>,
    tools: Vec<ToolAuditEntry>,
    findings: Vec<AuditFinding>,
    error_count: usize,
    warning_count: usize,
    strict: bool,
    passed: bool,
}

/// Executes `taut schema-audit <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_schema_audit(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SCHEMA_AUDIT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut max_schema_bytes: usize = DEFAULT_MAX_SCHEMA_BYTES;
    let mut max_properties: Option<usize> = None;
    let mut max_tools_per_node: usize = MAX_TOOLS_PER_NODE;
    let mut require_required_fields = false;
    let mut forbidden_side_effects: BTreeSet<u8> = BTreeSet::new();
    let mut strict = false;
    let mut json_mode = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-schema-bytes" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-schema-bytes".to_string())?;
                max_schema_bytes = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-schema-bytes '{val}'"))?;
            }
            "--max-properties" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-properties".to_string())?;
                max_properties = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --max-properties '{val}'"))?,
                );
            }
            "--max-tools-per-node" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-tools-per-node".to_string())?;
                max_tools_per_node = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-tools-per-node '{val}'"))?;
            }
            "--require-required-fields" => {
                require_required_fields = true;
            }
            "--forbid-side-effect" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --forbid-side-effect".to_string())?;
                let cls = parse_side_effect_class(val)?;
                forbidden_side_effects.insert(cls as u8);
            }
            "--strict" => {
                strict = true;
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut schema-audit'"));
            }
            path => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{path}' for 'taut schema-audit'"
                    ));
                }
                bundle_path = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let bpath = bundle_path
        .ok_or_else(|| "taut schema-audit requires a <BUNDLE.taut> file path".to_string())?;
    let raw_bundle = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let report = audit_bundle(
        &bundle,
        max_schema_bytes,
        max_properties,
        max_tools_per_node,
        require_required_fields,
        &forbidden_side_effects,
        strict,
    );

    let rendered = if json_mode {
        render_json(&report)
    } else {
        render_human(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(format!(
            "{rendered}\n\nschema audit failed ({} error(s), {} warning(s){})",
            report.error_count,
            report.warning_count,
            if report.strict { ", strict mode" } else { "" }
        ))
    }
}

fn audit_bundle(
    bundle: &TautBundle,
    max_schema_bytes: usize,
    max_properties: Option<usize>,
    max_tools_per_node: usize,
    require_required_fields: bool,
    forbidden_side_effects: &BTreeSet<u8>,
    strict: bool,
) -> SchemaAuditReport {
    let mut findings = Vec::new();
    let mut tool_node_refs: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut max_tools_per_node_observed = 0usize;

    let tools_by_id: BTreeMap<u32, &taut_format::ToolRecord> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, t))
        .collect();

    for node in bundle.graph().nodes() {
        let count = node.tool_ids.len();
        if count > max_tools_per_node_observed {
            max_tools_per_node_observed = count;
        }
        if count > max_tools_per_node {
            findings.push(AuditFinding {
                severity: Severity::Error,
                code: "NODE_TOOL_CAP_EXCEEDED",
                subject: format!("node#{}", node.node_id),
                message: format!(
                    "node #{} binds {} tools, exceeding --max-tools-per-node {}",
                    node.node_id, count, max_tools_per_node
                ),
            });
        }
        for &tid in &node.tool_ids {
            tool_node_refs.entry(tid).or_default().push(node.node_id);
            if let Some(tool) = tools_by_id.get(&tid) {
                if tool.side_effect_class == SideEffectClass::ExternalIrreversible
                    && node.escape_policy.max_retries > 0
                {
                    findings.push(AuditFinding {
                        severity: Severity::Warning,
                        code: "IRREVERSIBLE_TOOL_WITH_RETRIES",
                        subject: format!("node#{}->{}", node.node_id, tool.name),
                        message: format!(
                            "external_irreversible tool '{}' is bound to node #{} with max_retries={} (prefer max_retries=0)",
                            tool.name, node.node_id, node.escape_policy.max_retries
                        ),
                    });
                }
            }
        }
    }

    let mut side_effect_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_schema_bytes = 0usize;
    let mut max_schema_bytes_observed = 0usize;
    let mut tool_entries = Vec::with_capacity(bundle.tools().tools().len());

    for tool in bundle.tools().tools() {
        let se_name = side_effect_label(tool.side_effect_class);
        *side_effect_counts.entry(se_name.to_string()).or_insert(0) += 1;

        let schema_bytes = tool.compact_schema.len();
        total_schema_bytes += schema_bytes;
        if schema_bytes > max_schema_bytes_observed {
            max_schema_bytes_observed = schema_bytes;
        }

        if schema_bytes > max_schema_bytes {
            findings.push(AuditFinding {
                severity: Severity::Error,
                code: "SCHEMA_BYTES_EXCEEDED",
                subject: tool.name.clone(),
                message: format!(
                    "compact_schema is {} bytes, exceeding --max-schema-bytes {}",
                    schema_bytes, max_schema_bytes
                ),
            });
        }

        if forbidden_side_effects.contains(&(tool.side_effect_class as u8)) {
            findings.push(AuditFinding {
                severity: Severity::Error,
                code: "FORBIDDEN_SIDE_EFFECT",
                subject: tool.name.clone(),
                message: format!(
                    "tool '{}' declares forbidden side-effect class '{}'",
                    tool.name, se_name
                ),
            });
        }

        if let Some(warn_msg) = check_side_effect_name_alignment(&tool.name, tool.side_effect_class)
        {
            findings.push(AuditFinding {
                severity: Severity::Warning,
                code: "SIDE_EFFECT_NAME_MISMATCH",
                subject: tool.name.clone(),
                message: warn_msg,
            });
        }

        let referenced_by_nodes = tool_node_refs
            .get(&tool.tool_id)
            .cloned()
            .unwrap_or_default();
        if referenced_by_nodes.is_empty() {
            findings.push(AuditFinding {
                severity: Severity::Warning,
                code: "UNREFERENCED_TOOL",
                subject: tool.name.clone(),
                message: format!(
                    "tool '{}' (id={}) is not referenced by any graph node",
                    tool.name, tool.tool_id
                ),
            });
        }

        let (valid_schema, property_count, required_count) = validate_tool_schema(
            &tool.name,
            &tool.compact_schema,
            max_properties,
            require_required_fields,
            &mut findings,
        );

        tool_entries.push(ToolAuditEntry {
            tool_id: tool.tool_id,
            name: tool.name.clone(),
            side_effect: se_name.to_string(),
            schema_bytes,
            property_count,
            required_count,
            referenced_by_nodes,
            valid_schema,
        });
    }

    let error_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warning_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();
    let passed = error_count == 0 && (!strict || warning_count == 0);

    SchemaAuditReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_tools: tool_entries.len(),
        total_nodes: bundle.graph().nodes().len(),
        total_schema_bytes,
        max_schema_bytes_observed,
        max_tools_per_node_observed,
        side_effect_counts,
        tools: tool_entries,
        findings,
        error_count,
        warning_count,
        strict,
        passed,
    }
}

fn validate_tool_schema(
    tool_name: &str,
    raw_bytes: &[u8],
    max_properties: Option<usize>,
    require_required_fields: bool,
    findings: &mut Vec<AuditFinding>,
) -> (bool, usize, usize) {
    let raw_str = match std::str::from_utf8(raw_bytes) {
        Ok(s) => s.trim(),
        Err(err) => {
            findings.push(AuditFinding {
                severity: Severity::Error,
                code: "SCHEMA_INVALID_UTF8",
                subject: tool_name.to_string(),
                message: format!("compact_schema is not valid UTF-8: {err}"),
            });
            return (false, 0, 0);
        }
    };

    let mut parser = JsonParser::new(raw_str);
    let root = match parser.parse_value().and_then(|v| {
        parser.expect_eof()?;
        Ok(v)
    }) {
        Ok(v) => v,
        Err(err) => {
            findings.push(AuditFinding {
                severity: Severity::Error,
                code: "SCHEMA_INVALID_JSON",
                subject: tool_name.to_string(),
                message: format!("compact_schema is not valid JSON: {err}"),
            });
            return (false, 0, 0);
        }
    };

    let obj = match root {
        JsonVal::Object(map) => map,
        _ => {
            findings.push(AuditFinding {
                severity: Severity::Error,
                code: "SCHEMA_NOT_OBJECT",
                subject: tool_name.to_string(),
                message: "top-level tool schema must be a JSON object".to_string(),
            });
            return (false, 0, 0);
        }
    };

    let mut valid = true;

    match obj.get("type") {
        Some(JsonVal::Str(t)) if t == "object" => {}
        Some(JsonVal::Str(other)) => {
            valid = false;
            findings.push(AuditFinding {
                severity: Severity::Error,
                code: "SCHEMA_TYPE_NOT_OBJECT",
                subject: tool_name.to_string(),
                message: format!("top-level schema \"type\" must be \"object\", got \"{other}\""),
            });
        }
        _ => {
            valid = false;
            findings.push(AuditFinding {
                severity: Severity::Error,
                code: "SCHEMA_MISSING_TYPE",
                subject: tool_name.to_string(),
                message: "top-level schema is missing \"type\": \"object\"".to_string(),
            });
        }
    }

    let mut prop_names = BTreeSet::new();
    if let Some(props_val) = obj.get("properties") {
        match props_val {
            JsonVal::Object(props_map) => {
                for (pname, pschema) in props_map {
                    prop_names.insert(pname.clone());
                    match pschema {
                        JsonVal::Object(pobj) => {
                            if let Some(ptype) = pobj.get("type") {
                                match ptype {
                                    JsonVal::Str(ts) if is_valid_json_schema_type(ts) => {}
                                    JsonVal::Str(ts) => {
                                        valid = false;
                                        findings.push(AuditFinding {
                                            severity: Severity::Error,
                                            code: "PROPERTY_INVALID_TYPE",
                                            subject: format!("{tool_name}.{pname}"),
                                            message: format!(
                                                "property '{pname}' has invalid JSON schema type '{ts}'"
                                            ),
                                        });
                                    }
                                    _ => {
                                        valid = false;
                                        findings.push(AuditFinding {
                                            severity: Severity::Error,
                                            code: "PROPERTY_INVALID_TYPE",
                                            subject: format!("{tool_name}.{pname}"),
                                            message: format!(
                                                "property '{pname}' field \"type\" must be a string"
                                            ),
                                        });
                                    }
                                }
                            } else {
                                valid = false;
                                findings.push(AuditFinding {
                                    severity: Severity::Error,
                                    code: "PROPERTY_MISSING_TYPE",
                                    subject: format!("{tool_name}.{pname}"),
                                    message: format!(
                                        "property '{pname}' is missing a \"type\" declaration"
                                    ),
                                });
                            }
                        }
                        _ => {
                            valid = false;
                            findings.push(AuditFinding {
                                severity: Severity::Error,
                                code: "PROPERTY_NOT_OBJECT",
                                subject: format!("{tool_name}.{pname}"),
                                message: format!("property '{pname}' schema must be a JSON object"),
                            });
                        }
                    }
                }
            }
            _ => {
                valid = false;
                findings.push(AuditFinding {
                    severity: Severity::Error,
                    code: "PROPERTIES_NOT_OBJECT",
                    subject: tool_name.to_string(),
                    message: "schema \"properties\" must be a JSON object".to_string(),
                });
            }
        }
    }

    if let Some(limit) = max_properties {
        if prop_names.len() > limit {
            valid = false;
            findings.push(AuditFinding {
                severity: Severity::Error,
                code: "MAX_PROPERTIES_EXCEEDED",
                subject: tool_name.to_string(),
                message: format!(
                    "tool schema defines {} properties, exceeding --max-properties {}",
                    prop_names.len(),
                    limit
                ),
            });
        }
    }

    let mut required_seen = BTreeSet::new();
    if let Some(req_val) = obj.get("required") {
        match req_val {
            JsonVal::Array(items) => {
                for item in items {
                    match item {
                        JsonVal::Str(rname) => {
                            if !required_seen.insert(rname.clone()) {
                                valid = false;
                                findings.push(AuditFinding {
                                    severity: Severity::Error,
                                    code: "DUPLICATE_REQUIRED_FIELD",
                                    subject: tool_name.to_string(),
                                    message: format!(
                                        "duplicate field '{rname}' in schema \"required\" array"
                                    ),
                                });
                            }
                            if !prop_names.contains(rname) {
                                valid = false;
                                findings.push(AuditFinding {
                                    severity: Severity::Error,
                                    code: "UNKNOWN_REQUIRED_FIELD",
                                    subject: tool_name.to_string(),
                                    message: format!(
                                        "\"required\" field '{rname}' is not declared in \"properties\""
                                    ),
                                });
                            }
                        }
                        _ => {
                            valid = false;
                            findings.push(AuditFinding {
                                severity: Severity::Error,
                                code: "REQUIRED_ENTRY_NOT_STRING",
                                subject: tool_name.to_string(),
                                message: "every entry in \"required\" must be a string".to_string(),
                            });
                        }
                    }
                }
            }
            _ => {
                valid = false;
                findings.push(AuditFinding {
                    severity: Severity::Error,
                    code: "REQUIRED_NOT_ARRAY",
                    subject: tool_name.to_string(),
                    message: "schema \"required\" must be a JSON array of strings".to_string(),
                });
            }
        }
    } else if require_required_fields && !prop_names.is_empty() {
        valid = false;
        findings.push(AuditFinding {
            severity: Severity::Error,
            code: "MISSING_REQUIRED_FIELDS",
            subject: tool_name.to_string(),
            message:
                "tool schema declares properties but omits \"required\" (--require-required-fields)"
                    .to_string(),
        });
    }

    if require_required_fields
        && !prop_names.is_empty()
        && required_seen.is_empty()
        && obj.contains_key("required")
    {
        valid = false;
        findings.push(AuditFinding {
            severity: Severity::Error,
            code: "EMPTY_REQUIRED_FIELDS",
            subject: tool_name.to_string(),
            message:
                "tool schema has empty \"required\" array despite declaring properties (--require-required-fields)"
                    .to_string(),
        });
    }

    (valid, prop_names.len(), required_seen.len())
}

fn is_valid_json_schema_type(ty: &str) -> bool {
    matches!(
        ty,
        "string" | "integer" | "number" | "boolean" | "array" | "object" | "null"
    )
}

fn check_side_effect_name_alignment(tool_name: &str, cls: SideEffectClass) -> Option<String> {
    let bare = tool_name
        .rsplit_once("::")
        .map(|(_, right)| right)
        .unwrap_or(tool_name)
        .to_ascii_lowercase();

    let irreversible_verbs = [
        "delete_",
        "drop_",
        "destroy_",
        "purge_",
        "refund_",
        "submit_refund",
        "charge_",
        "send_",
        "publish_",
        "deploy_",
        "transfer_",
    ];
    let mutating_verbs = [
        "create_", "update_", "write_", "patch_", "set_", "put_", "mutate_",
    ];

    if cls == SideEffectClass::ReadOnly {
        if irreversible_verbs
            .iter()
            .any(|p| bare.starts_with(p) || bare == *p)
        {
            return Some(format!(
                "tool '{tool_name}' has an irreversible-sounding name but is classified as read_only"
            ));
        }
        if mutating_verbs.iter().any(|p| bare.starts_with(p)) {
            return Some(format!(
                "tool '{tool_name}' has a mutating-sounding name but is classified as read_only"
            ));
        }
    }
    None
}

const fn side_effect_label(cls: SideEffectClass) -> &'static str {
    match cls {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn render_human(report: &SchemaAuditReport) -> String {
    let mut out = String::new();
    let verdict = if report.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "Taut Schema & Capability Audit [{verdict}] - {} v{}",
        report.bundle_name, report.bundle_version
    );
    let _ = writeln!(
        out,
        "Summary: {} tool(s), {} node(s), {} total schema bytes (max {} B/tool), max {} tool(s)/node, idle_context_tokens={}",
        report.total_tools,
        report.total_nodes,
        report.total_schema_bytes,
        report.max_schema_bytes_observed,
        report.max_tools_per_node_observed,
        idle_context_overhead()
    );
    let _ = writeln!(
        out,
        "Findings: {} error(s), {} warning(s){}",
        report.error_count,
        report.warning_count,
        if report.strict { " (strict)" } else { "" }
    );

    if !report.tools.is_empty() {
        let _ = writeln!(out, "Tools:");
        for t in &report.tools {
            let status = if t.valid_schema { "OK" } else { "INVALID" };
            let _ = writeln!(
                out,
                "  - [{}] {} (id={}, side_effect={}, bytes={}, props={}, required={}, nodes={:?})",
                status,
                t.name,
                t.tool_id,
                t.side_effect,
                t.schema_bytes,
                t.property_count,
                t.required_count,
                t.referenced_by_nodes
            );
        }
    }

    if !report.findings.is_empty() {
        let _ = writeln!(out, "Audit Findings:");
        for f in &report.findings {
            let _ = writeln!(
                out,
                "  - [{}] {} ({}): {}",
                f.severity.as_str().to_ascii_uppercase(),
                f.code,
                f.subject,
                f.message
            );
        }
    }

    out.trim_end_matches('\n').to_string()
}

fn render_json(report: &SchemaAuditReport) -> String {
    let mut out = String::new();
    out.push('{');
    let _ = write!(
        out,
        "\"bundle_name\":{},\"bundle_version\":{},\"passed\":{},\"strict\":{},\"idle_context_tokens\":{},\"total_tools\":{},\"total_nodes\":{},\"total_schema_bytes\":{},\"max_schema_bytes_observed\":{},\"max_tools_per_node_observed\":{},\"error_count\":{},\"warning_count\":{},\"side_effect_counts\":{{",
        json_str(&report.bundle_name),
        json_str(&report.bundle_version),
        report.passed,
        report.strict,
        idle_context_overhead(),
        report.total_tools,
        report.total_nodes,
        report.total_schema_bytes,
        report.max_schema_bytes_observed,
        report.max_tools_per_node_observed,
        report.error_count,
        report.warning_count,
    );

    for (idx, (k, v)) in report.side_effect_counts.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{}:{v}", json_str(k));
    }
    out.push_str("},\"tools\":[");

    for (idx, t) in report.tools.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"tool_id\":{},\"name\":{},\"side_effect\":{},\"schema_bytes\":{},\"property_count\":{},\"required_count\":{},\"referenced_by_nodes\":{},\"valid_schema\":{}}}",
            t.tool_id,
            json_str(&t.name),
            json_str(&t.side_effect),
            t.schema_bytes,
            t.property_count,
            t.required_count,
            json_u32_array(&t.referenced_by_nodes),
            t.valid_schema,
        );
    }

    out.push_str("],\"findings\":[");
    for (idx, f) in report.findings.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"severity\":{},\"code\":{},\"subject\":{},\"message\":{}}}",
            json_str(f.severity.as_str()),
            json_str(f.code),
            json_str(&f.subject),
            json_str(&f.message),
        );
    }
    out.push_str("]}");
    out
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_u32_array(items: &[u32]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{item}");
    }
    out.push(']');
    out
}

#[derive(Debug, Clone)]
enum JsonVal {
    Str(String),
    Num,
    Bool,
    Null,
    Array(Vec<JsonVal>),
    Object(BTreeMap<String, JsonVal>),
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn expect_eof(&mut self) -> Result<(), String> {
        self.skip_ws();
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(format!("unexpected trailing input at byte {}", self.pos))
        }
    }

    fn parse_value(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        if self.pos >= self.bytes.len() {
            return Err("unexpected end of JSON".to_string());
        }
        match self.bytes[self.pos] {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonVal::Str),
            b'-' | b'0'..=b'9' => self.parse_number(),
            b't' => self.parse_lit(b"true", JsonVal::Bool),
            b'f' => self.parse_lit(b"false", JsonVal::Bool),
            b'n' => self.parse_lit(b"null", JsonVal::Null),
            other => Err(format!(
                "unexpected character '{}' at byte {}",
                other as char, self.pos
            )),
        }
    }

    fn parse_lit(&mut self, lit: &[u8], val: JsonVal) -> Result<JsonVal, String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("invalid JSON literal at byte {}", self.pos))
        }
    }

    fn parse_number(&mut self) -> Result<JsonVal, String> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let digit_start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == digit_start {
            return Err(format!("invalid number at byte {start}"));
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        Ok(JsonVal::Num)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(format!("expected '\"' at byte {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| "unterminated string escape".to_string())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    other => {
                        return Err(format!("unsupported escape '\\{}'", other as char));
                    }
                }
            } else {
                let rest = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| "invalid UTF-8 in JSON string".to_string())?;
                let ch = rest
                    .chars()
                    .next()
                    .ok_or_else(|| "unterminated string".to_string())?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_array(&mut self) -> Result<JsonVal, String> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(items));
                }
                _ => {
                    return Err(format!("expected ',' or ']' at byte {}", self.pos));
                }
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonVal, String> {
        self.pos += 1;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(format!("expected ':' after '{key}' at byte {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(map));
                }
                _ => {
                    return Err(format!("expected ',' or '}}' at byte {}", self.pos));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_well_formed_tool_schema_and_counts_properties() {
        let schema = br#"{"type":"object","properties":{"cluster":{"type":"string"},"window":{"type":"integer"}},"required":["cluster"]}"#;
        let mut findings = Vec::new();
        let (valid, props, req) =
            validate_tool_schema("fetch_logs", schema, Some(4), true, &mut findings);
        assert!(valid);
        assert_eq!(props, 2);
        assert_eq!(req, 1);
        assert!(findings.is_empty());
    }

    #[test]
    fn catches_unknown_required_field_and_invalid_property_type() {
        let schema = br#"{"type":"object","properties":{"id":{"type":"bigint"}},"required":["missing_prop"]}"#;
        let mut findings = Vec::new();
        let (valid, _, _) = validate_tool_schema("broken_tool", schema, None, false, &mut findings);
        assert!(!valid);
        assert!(findings.iter().any(|f| f.code == "PROPERTY_INVALID_TYPE"));
        assert!(findings.iter().any(|f| f.code == "UNKNOWN_REQUIRED_FIELD"));
    }

    #[test]
    fn flags_side_effect_naming_mismatch_on_read_only_tools() {
        let warn =
            check_side_effect_name_alignment("ops::delete_cluster", SideEffectClass::ReadOnly);
        assert!(warn.is_some());
        let ok = check_side_effect_name_alignment(
            "ops::delete_cluster",
            SideEffectClass::ExternalIrreversible,
        );
        assert!(ok.is_none());
    }
}
