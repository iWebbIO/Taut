use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{
    crc32, SideEffectClass, TautBundle, FORMAT_VERSION_MAJOR, FORMAT_VERSION_MINOR,
    IDLE_CONTEXT_TOKENS,
};
use taut_router::local_routing_llm_tokens;

use crate::lock_cmd::sha256_hex;

const SBOM_SCHEMA_VERSION: u32 = 1;

const SBOM_USAGE: &str = "\
USAGE:
    taut sbom <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --format <spdx|cyclonedx|json>  Output SBOM format (default: spdx)
    -o, --out <FILE>                Write SBOM output to FILE instead of stdout
    -h, --help                      Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SbomFormat {
    Spdx,
    CycloneDx,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCapability {
    pub tool_id: u32,
    pub name: String,
    pub side_effect_class: SideEffectClass,
    pub schema_bytes: usize,
    pub schema_sha256: String,
    pub referenced_by_nodes: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideEffectSummary {
    pub read_only: usize,
    pub idempotent_write: usize,
    pub state_mutating: usize,
    pub external_irreversible: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleSbom {
    pub bundle_name: String,
    pub bundle_version: String,
    pub compiler_version: String,
    pub compiled_at_epoch_secs: u64,
    pub compiled_at_iso8601: String,
    pub format_version: String,
    pub bytes: usize,
    pub crc32: u32,
    pub sha256: String,
    pub reproducible_build: bool,
    pub idle_context_tokens: usize,
    pub local_routing_llm_tokens: usize,
    pub external_runtime_dependencies: usize,
    pub skills: Vec<String>,
    pub node_count: usize,
    pub shard_count: usize,
    pub vector_count: usize,
    pub max_shard_tokens: u16,
    pub tools: Vec<ToolCapability>,
    pub side_effects: SideEffectSummary,
}

/// Executes `taut sbom <BUNDLE.taut> [--format spdx|cyclonedx|json] [-o <FILE>]`.
pub fn cmd_sbom(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SBOM_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut format = SbomFormat::Spdx;
    let mut out_path: Option<PathBuf> = None;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--format" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.to_ascii_lowercase().as_str() {
                    "spdx" | "spdx-json" => SbomFormat::Spdx,
                    "cyclonedx" | "cdx" | "cyclonedx-json" => SbomFormat::CycloneDx,
                    "json" | "taut" => SbomFormat::Json,
                    other => {
                        return Err(format!(
                            "unknown format '{other}' for 'taut sbom' (expected spdx, cyclonedx, or json)"
                        ));
                    }
                };
            }
            "-o" | "--out" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut sbom'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected positional argument '{positional}' for 'taut sbom'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let path = bundle_path
        .ok_or_else(|| "missing <BUNDLE.taut> argument. Run 'taut sbom --help'.".to_string())?;
    let bytes =
        fs::read(&path).map_err(|e| format!("failed to read bundle '{}': {e}", path.display()))?;
    let bundle = TautBundle::decode(&bytes)
        .map_err(|e| format!("failed to decode bundle '{}': {e}", path.display()))?;

    let sbom = build_sbom(&bundle, &bytes);
    let rendered = render_sbom(&sbom, format);

    if let Some(out) = out_path {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!(
                        "failed to create output directory '{}': {e}",
                        parent.display()
                    )
                })?;
            }
        }
        fs::write(&out, &rendered)
            .map_err(|e| format!("failed to write SBOM to '{}': {e}", out.display()))?;
        Ok(format!(
            "Wrote {} SBOM ({} bytes, {} skills, {} tools) to {}",
            format_name(format),
            rendered.len(),
            sbom.skills.len(),
            sbom.tools.len(),
            out.display()
        ))
    } else {
        Ok(rendered)
    }
}

/// Builds a deterministic [`BundleSbom`] from a decoded [`TautBundle`] and its raw bytes.
pub fn build_sbom(bundle: &TautBundle, raw_bytes: &[u8]) -> BundleSbom {
    let meta = bundle.metadata();
    let digest_sha256 = sha256_hex(raw_bytes);
    let digest_crc32 = crc32(raw_bytes);

    let mut skills = meta.skill_names.clone();
    skills.sort();
    skills.dedup();

    let mut tool_refs: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for node in bundle.graph().nodes() {
        for &tool_id in &node.tool_ids {
            tool_refs.entry(tool_id).or_default().push(node.node_id);
        }
    }
    for nodes in tool_refs.values_mut() {
        nodes.sort_unstable();
        nodes.dedup();
    }

    let mut side_effects = SideEffectSummary {
        read_only: 0,
        idempotent_write: 0,
        state_mutating: 0,
        external_irreversible: 0,
    };

    let mut tools: Vec<ToolCapability> = bundle
        .tools()
        .tools()
        .iter()
        .map(|tool| {
            match tool.side_effect_class {
                SideEffectClass::ReadOnly => side_effects.read_only += 1,
                SideEffectClass::IdempotentWrite => side_effects.idempotent_write += 1,
                SideEffectClass::StateMutating => side_effects.state_mutating += 1,
                SideEffectClass::ExternalIrreversible => side_effects.external_irreversible += 1,
            }
            ToolCapability {
                tool_id: tool.tool_id,
                name: tool.name.clone(),
                side_effect_class: tool.side_effect_class,
                schema_bytes: tool.compact_schema.len(),
                schema_sha256: sha256_hex(&tool.compact_schema),
                referenced_by_nodes: tool_refs.remove(&tool.tool_id).unwrap_or_default(),
            }
        })
        .collect();
    tools.sort_by_key(|t| t.tool_id);

    let max_shard_tokens = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count)
        .max()
        .unwrap_or(0);

    BundleSbom {
        bundle_name: meta.bundle_name.clone(),
        bundle_version: meta.bundle_version.clone(),
        compiler_version: meta.compiler_version.clone(),
        compiled_at_epoch_secs: meta.compiled_at_epoch_secs,
        compiled_at_iso8601: format_epoch_iso8601(meta.compiled_at_epoch_secs),
        format_version: format!("{FORMAT_VERSION_MAJOR}.{FORMAT_VERSION_MINOR}"),
        bytes: raw_bytes.len(),
        crc32: digest_crc32,
        sha256: digest_sha256,
        reproducible_build: meta.compiled_at_epoch_secs == 0,
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        local_routing_llm_tokens: local_routing_llm_tokens(),
        external_runtime_dependencies: 0,
        skills,
        node_count: bundle.graph().nodes().len(),
        shard_count: bundle.shards().shards().len(),
        vector_count: bundle.summary().vector_count,
        max_shard_tokens,
        tools,
        side_effects,
    }
}

/// Renders a [`BundleSbom`] into the requested deterministic JSON format.
pub fn render_sbom(sbom: &BundleSbom, format: SbomFormat) -> String {
    match format {
        SbomFormat::Spdx => render_spdx(sbom),
        SbomFormat::CycloneDx => render_cyclonedx(sbom),
        SbomFormat::Json => render_native_json(sbom),
    }
}

fn format_name(format: SbomFormat) -> &'static str {
    match format {
        SbomFormat::Spdx => "SPDX 2.3",
        SbomFormat::CycloneDx => "CycloneDX 1.5",
        SbomFormat::Json => "Taut JSON",
    }
}

fn side_effect_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn render_spdx(sbom: &BundleSbom) -> String {
    let mut out = String::new();
    let root_id = format!("SPDXRef-Bundle-{}", spdx_id_sanitize(&sbom.bundle_name));
    let short_sha = &sbom.sha256[..16];
    let doc_ns = format!(
        "https://taut.dev/spdx/{}-{}-{}",
        spdx_id_sanitize(&sbom.bundle_name),
        spdx_id_sanitize(&sbom.bundle_version),
        short_sha
    );

    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"spdxVersion\": \"SPDX-2.3\",");
    let _ = writeln!(out, "  \"dataLicense\": \"CC0-1.0\",");
    let _ = writeln!(out, "  \"SPDXID\": \"SPDXRef-DOCUMENT\",");
    let _ = writeln!(
        out,
        "  \"name\": \"{}\",",
        json_escape(&format!("{}-{}", sbom.bundle_name, sbom.bundle_version))
    );
    let _ = writeln!(
        out,
        "  \"documentNamespace\": \"{}\",",
        json_escape(&doc_ns)
    );
    let _ = writeln!(out, "  \"creationInfo\": {{");
    let _ = writeln!(
        out,
        "    \"created\": \"{}\",",
        json_escape(&sbom.compiled_at_iso8601)
    );
    let _ = writeln!(
        out,
        "    \"creators\": [\"Tool: taut-{}\"]",
        json_escape(env!("CARGO_PKG_VERSION"))
    );
    let _ = writeln!(out, "  }},");

    // Packages: root bundle + each skill + each scoped tool
    let _ = writeln!(out, "  \"packages\": [");

    // Root bundle package
    let root_comment = format!(
        "format=taut-v{}; crc32=0x{:08x}; bytes={}; idle_context_tokens={}; local_routing_llm_tokens={}; external_runtime_dependencies={}; reproducible_build={}; max_shard_tokens={}",
        sbom.format_version,
        sbom.crc32,
        sbom.bytes,
        sbom.idle_context_tokens,
        sbom.local_routing_llm_tokens,
        sbom.external_runtime_dependencies,
        sbom.reproducible_build,
        sbom.max_shard_tokens
    );
    let total_packages = 1 + sbom.skills.len() + sbom.tools.len();
    let mut pkg_idx = 0usize;

    let _ = writeln!(out, "    {{");
    let _ = writeln!(out, "      \"SPDXID\": \"{}\",", json_escape(&root_id));
    let _ = writeln!(
        out,
        "      \"name\": \"{}\",",
        json_escape(&sbom.bundle_name)
    );
    let _ = writeln!(
        out,
        "      \"versionInfo\": \"{}\",",
        json_escape(&sbom.bundle_version)
    );
    let _ = writeln!(out, "      \"downloadLocation\": \"NOASSERTION\",");
    let _ = writeln!(out, "      \"filesAnalyzed\": false,");
    let _ = writeln!(out, "      \"primaryPackagePurpose\": \"APPLICATION\",");
    let _ = writeln!(out, "      \"checksums\": [");
    let _ = writeln!(
        out,
        "        {{\"algorithm\": \"SHA256\", \"checksumValue\": \"{}\"}}",
        json_escape(&sbom.sha256)
    );
    let _ = writeln!(out, "      ],");
    let _ = writeln!(out, "      \"comment\": \"{}\"", json_escape(&root_comment));
    pkg_idx += 1;
    let _ = writeln!(
        out,
        "    }}{}",
        if pkg_idx < total_packages { "," } else { "" }
    );

    let mut child_ids: Vec<String> = Vec::with_capacity(sbom.skills.len() + sbom.tools.len());

    for (idx, skill) in sbom.skills.iter().enumerate() {
        let spdx_id = format!("SPDXRef-Skill-{}-{}", idx + 1, spdx_id_sanitize(skill));
        child_ids.push(spdx_id.clone());
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "      \"SPDXID\": \"{}\",", json_escape(&spdx_id));
        let _ = writeln!(out, "      \"name\": \"{}\",", json_escape(skill));
        let _ = writeln!(
            out,
            "      \"versionInfo\": \"{}\",",
            json_escape(&sbom.bundle_version)
        );
        let _ = writeln!(out, "      \"downloadLocation\": \"NOASSERTION\",");
        let _ = writeln!(out, "      \"filesAnalyzed\": false,");
        let _ = writeln!(out, "      \"primaryPackagePurpose\": \"LIBRARY\",");
        let _ = writeln!(
            out,
            "      \"comment\": \"Compiled Taut skill component (idle_context_tokens=0)\""
        );
        pkg_idx += 1;
        let _ = writeln!(
            out,
            "    }}{}",
            if pkg_idx < total_packages { "," } else { "" }
        );
    }

    for tool in &sbom.tools {
        let spdx_id = format!(
            "SPDXRef-Tool-{}-{}",
            tool.tool_id,
            spdx_id_sanitize(&tool.name)
        );
        child_ids.push(spdx_id.clone());
        let comment = format!(
            "side_effect_class={}; schema_bytes={}; referenced_by_nodes={}",
            side_effect_label(tool.side_effect_class),
            tool.schema_bytes,
            format_u32_list(&tool.referenced_by_nodes)
        );
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "      \"SPDXID\": \"{}\",", json_escape(&spdx_id));
        let _ = writeln!(out, "      \"name\": \"{}\",", json_escape(&tool.name));
        let _ = writeln!(out, "      \"versionInfo\": \"tool-{}\",", tool.tool_id);
        let _ = writeln!(out, "      \"downloadLocation\": \"NOASSERTION\",");
        let _ = writeln!(out, "      \"filesAnalyzed\": false,");
        let _ = writeln!(out, "      \"primaryPackagePurpose\": \"OTHER\",");
        let _ = writeln!(out, "      \"checksums\": [");
        let _ = writeln!(
            out,
            "        {{\"algorithm\": \"SHA256\", \"checksumValue\": \"{}\"}}",
            json_escape(&tool.schema_sha256)
        );
        let _ = writeln!(out, "      ],");
        let _ = writeln!(out, "      \"comment\": \"{}\"", json_escape(&comment));
        pkg_idx += 1;
        let _ = writeln!(
            out,
            "    }}{}",
            if pkg_idx < total_packages { "," } else { "" }
        );
    }

    let _ = writeln!(out, "  ],");

    // Relationships
    let _ = writeln!(out, "  \"relationships\": [");
    let total_rels = 1 + child_ids.len();
    let _ = writeln!(
        out,
        "    {{\"spdxElementId\": \"SPDXRef-DOCUMENT\", \"relationshipType\": \"DESCRIBES\", \"relatedSpdxElement\": \"{}\"}}{}",
        json_escape(&root_id),
        if total_rels > 1 { "," } else { "" }
    );
    for (idx, child_id) in child_ids.iter().enumerate() {
        let trailing = if idx + 1 < child_ids.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {{\"spdxElementId\": \"{}\", \"relationshipType\": \"CONTAINS\", \"relatedSpdxElement\": \"{}\"}}{}",
            json_escape(&root_id),
            json_escape(child_id),
            trailing
        );
    }
    let _ = writeln!(out, "  ]");
    let _ = write!(out, "}}");
    out
}

fn render_cyclonedx(sbom: &BundleSbom) -> String {
    let mut out = String::new();
    let serial = deterministic_urn_uuid(&sbom.sha256);
    let root_ref = format!("taut:bundle:{}@{}", sbom.bundle_name, sbom.bundle_version);

    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"bomFormat\": \"CycloneDX\",");
    let _ = writeln!(out, "  \"specVersion\": \"1.5\",");
    let _ = writeln!(out, "  \"serialNumber\": \"{}\",", json_escape(&serial));
    let _ = writeln!(out, "  \"version\": 1,");
    let _ = writeln!(out, "  \"metadata\": {{");
    let _ = writeln!(
        out,
        "    \"timestamp\": \"{}\",",
        json_escape(&sbom.compiled_at_iso8601)
    );
    let _ = writeln!(out, "    \"tools\": [");
    let _ = writeln!(
        out,
        "      {{\"vendor\": \"Taut\", \"name\": \"taut\", \"version\": \"{}\"}}",
        json_escape(env!("CARGO_PKG_VERSION"))
    );
    let _ = writeln!(out, "    ],");
    let _ = writeln!(out, "    \"component\": {{");
    let _ = writeln!(out, "      \"type\": \"application\",");
    let _ = writeln!(out, "      \"bom-ref\": \"{}\",", json_escape(&root_ref));
    let _ = writeln!(
        out,
        "      \"name\": \"{}\",",
        json_escape(&sbom.bundle_name)
    );
    let _ = writeln!(
        out,
        "      \"version\": \"{}\",",
        json_escape(&sbom.bundle_version)
    );
    let _ = writeln!(out, "      \"hashes\": [");
    let _ = writeln!(
        out,
        "        {{\"alg\": \"SHA-256\", \"content\": \"{}\"}}",
        json_escape(&sbom.sha256)
    );
    let _ = writeln!(out, "      ],");
    let _ = writeln!(out, "      \"properties\": [");
    let _ = writeln!(
        out,
        "        {{\"name\": \"taut:format_version\", \"value\": \"{}\"}},",
        json_escape(&sbom.format_version)
    );
    let _ = writeln!(
        out,
        "        {{\"name\": \"taut:crc32\", \"value\": \"0x{:08x}\"}},",
        sbom.crc32
    );
    let _ = writeln!(
        out,
        "        {{\"name\": \"taut:bytes\", \"value\": \"{}\"}},",
        sbom.bytes
    );
    let _ = writeln!(
        out,
        "        {{\"name\": \"taut:idle_context_tokens\", \"value\": \"{}\"}},",
        sbom.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "        {{\"name\": \"taut:local_routing_llm_tokens\", \"value\": \"{}\"}},",
        sbom.local_routing_llm_tokens
    );
    let _ = writeln!(
        out,
        "        {{\"name\": \"taut:external_runtime_dependencies\", \"value\": \"{}\"}},",
        sbom.external_runtime_dependencies
    );
    let _ = writeln!(
        out,
        "        {{\"name\": \"taut:reproducible_build\", \"value\": \"{}\"}}",
        sbom.reproducible_build
    );
    let _ = writeln!(out, "      ]");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "  }},");

    let mut comp_refs: Vec<String> = Vec::with_capacity(sbom.skills.len() + sbom.tools.len());
    let total_components = sbom.skills.len() + sbom.tools.len();
    let mut comp_idx = 0usize;

    let _ = writeln!(out, "  \"components\": [");
    for skill in &sbom.skills {
        let bom_ref = format!("taut:skill:{}@{}", skill, sbom.bundle_version);
        comp_refs.push(bom_ref.clone());
        comp_idx += 1;
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "      \"type\": \"library\",");
        let _ = writeln!(out, "      \"bom-ref\": \"{}\",", json_escape(&bom_ref));
        let _ = writeln!(out, "      \"name\": \"{}\",", json_escape(skill));
        let _ = writeln!(
            out,
            "      \"version\": \"{}\",",
            json_escape(&sbom.bundle_version)
        );
        let _ = writeln!(out, "      \"properties\": [");
        let _ = writeln!(
            out,
            "        {{\"name\": \"taut:component_kind\", \"value\": \"skill\"}},"
        );
        let _ = writeln!(
            out,
            "        {{\"name\": \"taut:idle_context_tokens\", \"value\": \"0\"}}"
        );
        let _ = writeln!(out, "      ]");
        let _ = writeln!(
            out,
            "    }}{}",
            if comp_idx < total_components { "," } else { "" }
        );
    }

    for tool in &sbom.tools {
        let bom_ref = format!("taut:tool:{}:{}", tool.tool_id, tool.name);
        comp_refs.push(bom_ref.clone());
        comp_idx += 1;
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "      \"type\": \"data\",");
        let _ = writeln!(out, "      \"bom-ref\": \"{}\",", json_escape(&bom_ref));
        let _ = writeln!(out, "      \"name\": \"{}\",", json_escape(&tool.name));
        let _ = writeln!(out, "      \"version\": \"tool-{}\",", tool.tool_id);
        let _ = writeln!(out, "      \"hashes\": [");
        let _ = writeln!(
            out,
            "        {{\"alg\": \"SHA-256\", \"content\": \"{}\"}}",
            json_escape(&tool.schema_sha256)
        );
        let _ = writeln!(out, "      ],");
        let _ = writeln!(out, "      \"properties\": [");
        let _ = writeln!(
            out,
            "        {{\"name\": \"taut:component_kind\", \"value\": \"tool\"}},"
        );
        let _ = writeln!(
            out,
            "        {{\"name\": \"taut:side_effect_class\", \"value\": \"{}\"}},",
            side_effect_label(tool.side_effect_class)
        );
        let _ = writeln!(
            out,
            "        {{\"name\": \"taut:schema_bytes\", \"value\": \"{}\"}},",
            tool.schema_bytes
        );
        let _ = writeln!(
            out,
            "        {{\"name\": \"taut:referenced_by_nodes\", \"value\": \"{}\"}}",
            format_u32_list(&tool.referenced_by_nodes)
        );
        let _ = writeln!(out, "      ]");
        let _ = writeln!(
            out,
            "    }}{}",
            if comp_idx < total_components { "," } else { "" }
        );
    }
    let _ = writeln!(out, "  ],");

    let _ = writeln!(out, "  \"dependencies\": [");
    let _ = writeln!(out, "    {{");
    let _ = writeln!(out, "      \"ref\": \"{}\",", json_escape(&root_ref));
    let _ = write!(out, "      \"dependsOn\": [");
    for (idx, dep) in comp_refs.iter().enumerate() {
        if idx > 0 {
            let _ = write!(out, ", ");
        }
        let _ = write!(out, "\"{}\"", json_escape(dep));
    }
    let _ = writeln!(out, "]");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "  ]");
    let _ = write!(out, "}}");
    out
}

fn render_native_json(sbom: &BundleSbom) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"sbom_version\": {SBOM_SCHEMA_VERSION},");
    let _ = writeln!(out, "  \"bundle\": {{");
    let _ = writeln!(out, "    \"name\": \"{}\",", json_escape(&sbom.bundle_name));
    let _ = writeln!(
        out,
        "    \"version\": \"{}\",",
        json_escape(&sbom.bundle_version)
    );
    let _ = writeln!(
        out,
        "    \"compiler_version\": \"{}\",",
        json_escape(&sbom.compiler_version)
    );
    let _ = writeln!(
        out,
        "    \"format_version\": \"{}\",",
        json_escape(&sbom.format_version)
    );
    let _ = writeln!(
        out,
        "    \"compiled_at_epoch_secs\": {},",
        sbom.compiled_at_epoch_secs
    );
    let _ = writeln!(
        out,
        "    \"compiled_at_iso8601\": \"{}\",",
        json_escape(&sbom.compiled_at_iso8601)
    );
    let _ = writeln!(out, "    \"nodes\": {},", sbom.node_count);
    let _ = writeln!(out, "    \"shards\": {},", sbom.shard_count);
    let _ = writeln!(out, "    \"vectors\": {},", sbom.vector_count);
    let _ = writeln!(out, "    \"max_shard_tokens\": {}", sbom.max_shard_tokens);
    let _ = writeln!(out, "  }},");

    let _ = writeln!(out, "  \"digests\": {{");
    let _ = writeln!(out, "    \"bytes\": {},", sbom.bytes);
    let _ = writeln!(out, "    \"crc32\": {},", sbom.crc32);
    let _ = writeln!(out, "    \"crc32_hex\": \"0x{:08x}\",", sbom.crc32);
    let _ = writeln!(out, "    \"sha256\": \"{}\"", json_escape(&sbom.sha256));
    let _ = writeln!(out, "  }},");

    let _ = writeln!(out, "  \"attestations\": {{");
    let _ = writeln!(
        out,
        "    \"idle_context_tokens\": {},",
        sbom.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "    \"local_routing_llm_tokens\": {},",
        sbom.local_routing_llm_tokens
    );
    let _ = writeln!(
        out,
        "    \"zero_external_runtime_dependencies\": {},",
        sbom.external_runtime_dependencies == 0
    );
    let _ = writeln!(
        out,
        "    \"reproducible_build\": {}",
        sbom.reproducible_build
    );
    let _ = writeln!(out, "  }},");

    let _ = writeln!(out, "  \"side_effect_summary\": {{");
    let _ = writeln!(out, "    \"read_only\": {},", sbom.side_effects.read_only);
    let _ = writeln!(
        out,
        "    \"idempotent_write\": {},",
        sbom.side_effects.idempotent_write
    );
    let _ = writeln!(
        out,
        "    \"state_mutating\": {},",
        sbom.side_effects.state_mutating
    );
    let _ = writeln!(
        out,
        "    \"external_irreversible\": {}",
        sbom.side_effects.external_irreversible
    );
    let _ = writeln!(out, "  }},");

    let _ = write!(out, "  \"skills\": [");
    for (idx, skill) in sbom.skills.iter().enumerate() {
        if idx > 0 {
            let _ = write!(out, ", ");
        }
        let _ = write!(out, "\"{}\"", json_escape(skill));
    }
    let _ = writeln!(out, "],");

    let _ = writeln!(out, "  \"tools\": [");
    for (idx, tool) in sbom.tools.iter().enumerate() {
        let trailing = if idx + 1 < sbom.tools.len() { "," } else { "" };
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "      \"tool_id\": {},", tool.tool_id);
        let _ = writeln!(out, "      \"name\": \"{}\",", json_escape(&tool.name));
        let _ = writeln!(
            out,
            "      \"side_effect_class\": \"{}\",",
            side_effect_label(tool.side_effect_class)
        );
        let _ = writeln!(out, "      \"schema_bytes\": {},", tool.schema_bytes);
        let _ = writeln!(
            out,
            "      \"schema_sha256\": \"{}\",",
            json_escape(&tool.schema_sha256)
        );
        let _ = write!(out, "      \"referenced_by_nodes\": [");
        for (n_idx, node_id) in tool.referenced_by_nodes.iter().enumerate() {
            if n_idx > 0 {
                let _ = write!(out, ", ");
            }
            let _ = write!(out, "{node_id}");
        }
        let _ = writeln!(out, "]");
        let _ = writeln!(out, "    }}{trailing}");
    }
    let _ = writeln!(out, "  ]");
    let _ = write!(out, "}}");
    out
}

fn spdx_id_sanitize(raw: &str) -> String {
    let mut sanitized = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' {
            sanitized.push(ch);
        } else {
            sanitized.push('-');
        }
    }
    if sanitized.is_empty() {
        "unnamed".to_string()
    } else {
        sanitized
    }
}

fn deterministic_urn_uuid(sha256_hex: &str) -> String {
    let h = if sha256_hex.len() >= 32 {
        &sha256_hex[..32]
    } else {
        "00000000000000000000000000000000"
    };
    format!(
        "urn:uuid:{}-{}-5{}-8{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        &h[17..20],
        &h[20..32]
    )
}

fn format_u32_list(values: &[u32]) -> String {
    let mut out = String::new();
    for (idx, v) in values.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{v}");
    }
    out
}

/// Converts a UNIX epoch timestamp in seconds into UTC ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`).
fn format_epoch_iso8601(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let secs_of_day = epoch_secs % 86_400;
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant civil_from_days algorithm (proleptic Gregorian calendar)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn json_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_iso8601_formats_known_timestamps() {
        assert_eq!(format_epoch_iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_epoch_iso8601(1_700_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn deterministic_urn_uuid_is_stable() {
        let sha = "a1b2c3d4e5f60718293a4b5c6d7e8f9011223344556677889900aabbccddeeff";
        let uuid = deterministic_urn_uuid(sha);
        assert_eq!(uuid, "urn:uuid:a1b2c3d4-e5f6-5718-893a-4b5c6d7e8f90");
    }

    #[test]
    fn spdx_id_sanitization_replaces_disallowed_chars() {
        assert_eq!(spdx_id_sanitize("billing_refund/v1"), "billing-refund-v1");
        assert_eq!(spdx_id_sanitize(""), "unnamed");
    }

    #[test]
    fn sbom_help_prints_usage() {
        let out = cmd_sbom(&["--help".to_string()]).expect("help should succeed");
        assert!(out.contains("taut sbom <BUNDLE.taut>"));
        assert!(out.contains("--format"));
    }

    #[test]
    fn sbom_rejects_unknown_format() {
        let err = cmd_sbom(&[
            "dummy.taut".to_string(),
            "--format".to_string(),
            "xml".to_string(),
        ])
        .expect_err("unknown format must fail");
        assert!(err.contains("unknown format 'xml'"));
    }
}
