use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_compiler::{optimize_bundle, OptimizeConfig};
use taut_format::{
    BundleContainer, SectionKind, SideEffectClass, TautBundle, FOOTER_SIZE, HEADER_SIZE,
    IDLE_CONTEXT_TOKENS, SECTION_ENTRY_SIZE,
};

const PROFILE_USAGE: &str = "\
USAGE:
    taut profile <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --top <N>     Number of heaviest shards and tools to highlight (default: 5)
    --json        Emit machine-readable JSON footprint profile
    -h, --help    Print help information";

#[derive(Debug, Clone, PartialEq)]
pub struct SectionProfile {
    pub name: &'static str,
    pub bytes: usize,
    pub pct: f64,
    pub item_count: u32,
    pub crc32: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardFootprint {
    pub shard_id: u32,
    pub bytes: usize,
    pub token_count: u16,
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolFootprint {
    pub tool_id: u32,
    pub name: String,
    pub schema_bytes: usize,
    pub total_bytes: usize,
    pub side_effect: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptimizationHeadroom {
    pub optimized_bytes: usize,
    pub reclaimable_bytes: usize,
    pub reclaimable_pct: f64,
    pub dead_nodes: usize,
    pub unused_shards: usize,
    pub unused_tools: usize,
    pub duplicate_vectors: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BundleProfile {
    pub bundle_name: String,
    pub bundle_version: String,
    pub total_bytes: usize,
    pub header_bytes: usize,
    pub directory_bytes: usize,
    pub footer_bytes: usize,
    pub framing_bytes: usize,
    pub payload_bytes: usize,
    pub idle_context_tokens: usize,
    pub vector_dim: u16,
    pub sections: Vec<SectionProfile>,
    pub heaviest_shards: Vec<ShardFootprint>,
    pub heaviest_tools: Vec<ToolFootprint>,
    pub headroom: OptimizationHeadroom,
}

/// Executes `taut profile <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_profile(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(PROFILE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut top_n: usize = 5;
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--top" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --top".to_string())?;
                top_n = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --top '{val}'"))?;
            }
            "--json" => json_mode = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut profile'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut profile'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let bpath = bundle_path.ok_or_else(|| {
        "taut profile requires a <BUNDLE.taut> path. Run 'taut profile --help'.".to_string()
    })?;

    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let profile = profile_bundle(&raw, top_n)?;

    if json_mode {
        Ok(render_json(&profile))
    } else {
        Ok(render_human(&profile))
    }
}

/// Computes exact byte ownership, heaviest entities, and optimization headroom for a `.taut` bundle.
pub fn profile_bundle(raw: &[u8], top_n: usize) -> Result<BundleProfile, String> {
    let container = BundleContainer::parse(raw).map_err(|e| format!("invalid container: {e}"))?;
    let bundle = TautBundle::decode(raw).map_err(|e| format!("invalid bundle: {e}"))?;

    let total_bytes = raw.len();
    let header_bytes = HEADER_SIZE;
    let directory_bytes = container.entries().len() * SECTION_ENTRY_SIZE;
    let footer_bytes = FOOTER_SIZE;
    let framing_bytes = header_bytes + directory_bytes + footer_bytes;

    let mut sections = Vec::with_capacity(container.entries().len());
    let mut payload_bytes = 0usize;
    for entry in container.entries() {
        let bytes = entry.length as usize;
        payload_bytes += bytes;
        let pct = if total_bytes == 0 {
            0.0
        } else {
            (bytes as f64 / total_bytes as f64) * 100.0
        };
        sections.push(SectionProfile {
            name: section_label(entry.kind),
            bytes,
            pct,
            item_count: entry.item_count,
            crc32: entry.crc32,
        });
    }

    let mut heaviest_shards: Vec<ShardFootprint> = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| {
            let preview: String = s.prompt.chars().take(48).collect();
            ShardFootprint {
                shard_id: s.shard_id,
                bytes: s.prompt.len(),
                token_count: s.token_count,
                preview,
            }
        })
        .collect();
    heaviest_shards.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| a.shard_id.cmp(&b.shard_id))
    });
    heaviest_shards.truncate(top_n);

    let mut heaviest_tools: Vec<ToolFootprint> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| ToolFootprint {
            tool_id: t.tool_id,
            name: t.name.clone(),
            schema_bytes: t.compact_schema.len(),
            total_bytes: t.name.len() + t.compact_schema.len(),
            side_effect: side_effect_label(t.side_effect_class),
        })
        .collect();
    heaviest_tools.sort_by(|a, b| {
        b.total_bytes
            .cmp(&a.total_bytes)
            .then_with(|| a.tool_id.cmp(&b.tool_id))
    });
    heaviest_tools.truncate(top_n);

    let opt = optimize_bundle(&bundle, &OptimizeConfig::default())
        .map_err(|e| format!("failed to compute optimization headroom: {e}"))?;
    let reclaimable_bytes = total_bytes.saturating_sub(opt.stats.bytes_after);
    let reclaimable_pct = if total_bytes == 0 {
        0.0
    } else {
        (reclaimable_bytes as f64 / total_bytes as f64) * 100.0
    };
    let headroom = OptimizationHeadroom {
        optimized_bytes: opt.stats.bytes_after,
        reclaimable_bytes,
        reclaimable_pct,
        dead_nodes: opt.stats.nodes_removed,
        unused_shards: opt.stats.shards_removed,
        unused_tools: opt.stats.tools_removed,
        duplicate_vectors: opt.stats.vectors_removed,
    };

    Ok(BundleProfile {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_bytes,
        header_bytes,
        directory_bytes,
        footer_bytes,
        framing_bytes,
        payload_bytes,
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        vector_dim: bundle.vectors().vector_dim(),
        sections,
        heaviest_shards,
        heaviest_tools,
        headroom,
    })
}

const fn section_label(kind: SectionKind) -> &'static str {
    match kind {
        SectionKind::Metadata => "metadata",
        SectionKind::Shards => "shards",
        SectionKind::Tools => "tools",
        SectionKind::Vectors => "vectors",
        SectionKind::Graph => "graph",
    }
}

const fn side_effect_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn render_human(p: &BundleProfile) -> String {
    let mut out = String::new();
    let framing_pct = if p.total_bytes == 0 {
        0.0
    } else {
        (p.framing_bytes as f64 / p.total_bytes as f64) * 100.0
    };
    let _ = writeln!(
        out,
        "TAUT PROFILE: {} v{} ({} bytes total | vector_dim={} | idle_context_tokens={})",
        p.bundle_name, p.bundle_version, p.total_bytes, p.vector_dim, p.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "Framing: {} bytes ({:.1}%: header={}, directory={}, footer={})",
        p.framing_bytes, framing_pct, p.header_bytes, p.directory_bytes, p.footer_bytes
    );
    let _ = writeln!(out, "Sections ({} bytes payload):", p.payload_bytes);
    for s in &p.sections {
        let _ = writeln!(
            out,
            "  - {:<10} {:>6} bytes ({:>5.1}%) | items={:<4} | CRC32=0x{:08x}",
            s.name, s.bytes, s.pct, s.item_count, s.crc32
        );
    }
    if !p.heaviest_shards.is_empty() {
        let _ = writeln!(out, "Heaviest Shards (top {}):", p.heaviest_shards.len());
        for sh in &p.heaviest_shards {
            let _ = writeln!(
                out,
                "  - shard#{:<3} {:>4} bytes ({:>2} tok): \"{}...\"",
                sh.shard_id, sh.bytes, sh.token_count, sh.preview
            );
        }
    }
    if !p.heaviest_tools.is_empty() {
        let _ = writeln!(out, "Heaviest Tools (top {}):", p.heaviest_tools.len());
        for t in &p.heaviest_tools {
            let _ = writeln!(
                out,
                "  - tool#{:<3} {:>4} bytes (schema={} B, {}): {}",
                t.tool_id, t.total_bytes, t.schema_bytes, t.side_effect, t.name
            );
        }
    }
    let _ = writeln!(
        out,
        "Optimization Headroom: {} -> {} bytes (reclaimable {} bytes, {:.1}% | dead_nodes={}, unused_shards={}, unused_tools={}, dup_vectors={})",
        p.total_bytes,
        p.headroom.optimized_bytes,
        p.headroom.reclaimable_bytes,
        p.headroom.reclaimable_pct,
        p.headroom.dead_nodes,
        p.headroom.unused_shards,
        p.headroom.unused_tools,
        p.headroom.duplicate_vectors
    );
    out.trim_end().to_string()
}

fn render_json(p: &BundleProfile) -> String {
    let sections: Vec<String> = p
        .sections
        .iter()
        .map(|s| {
            format!(
                "{{\"name\":\"{}\",\"bytes\":{},\"pct\":{:.2},\"item_count\":{},\"crc32\":\"0x{:08x}\"}}",
                s.name, s.bytes, s.pct, s.item_count, s.crc32
            )
        })
        .collect();
    let shards: Vec<String> = p
        .heaviest_shards
        .iter()
        .map(|sh| {
            format!(
                "{{\"shard_id\":{},\"bytes\":{},\"token_count\":{},\"preview\":\"{}\"}}",
                sh.shard_id,
                sh.bytes,
                sh.token_count,
                escape_json(&sh.preview)
            )
        })
        .collect();
    let tools: Vec<String> = p
        .heaviest_tools
        .iter()
        .map(|t| {
            format!(
                "{{\"tool_id\":{},\"name\":\"{}\",\"schema_bytes\":{},\"total_bytes\":{},\"side_effect\":\"{}\"}}",
                t.tool_id,
                escape_json(&t.name),
                t.schema_bytes,
                t.total_bytes,
                t.side_effect
            )
        })
        .collect();

    format!(
        "{{\"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\"total_bytes\":{},\
         \"header_bytes\":{},\"directory_bytes\":{},\"footer_bytes\":{},\"framing_bytes\":{},\
         \"payload_bytes\":{},\"vector_dim\":{},\"idle_context_tokens\":{},\
         \"sections\":[{}],\"heaviest_shards\":[{}],\"heaviest_tools\":[{}],\
         \"headroom\":{{\"optimized_bytes\":{},\"reclaimable_bytes\":{},\"reclaimable_pct\":{:.2},\
         \"dead_nodes\":{},\"unused_shards\":{},\"unused_tools\":{},\"duplicate_vectors\":{}}}}}",
        escape_json(&p.bundle_name),
        escape_json(&p.bundle_version),
        p.total_bytes,
        p.header_bytes,
        p.directory_bytes,
        p.footer_bytes,
        p.framing_bytes,
        p.payload_bytes,
        p.vector_dim,
        p.idle_context_tokens,
        sections.join(","),
        shards.join(","),
        tools.join(","),
        p.headroom.optimized_bytes,
        p.headroom.reclaimable_bytes,
        p.headroom.reclaimable_pct,
        p.headroom.dead_nodes,
        p.headroom.unused_shards,
        p.headroom.unused_tools,
        p.headroom.duplicate_vectors
    )
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use taut_compiler::{compile_sources, CompileOptions};

    #[test]
    fn profile_accounts_for_every_byte_and_ranks_heaviest_entities() {
        let billing = include_str!("../../../examples/multi-skill/billing_refund.taut.toml");
        let git = include_str!("../../../examples/multi-skill/git_release.taut.toml");
        let incident = include_str!("../../../examples/multi-skill/incident_triage.taut.toml");
        let artifact = compile_sources(
            &[billing, git, incident],
            &CompileOptions::new("ops-suite", "0.8.0"),
        )
        .expect("compile");

        let profile = profile_bundle(&artifact.bytes, 3).expect("profile");
        assert_eq!(
            profile.framing_bytes + profile.payload_bytes,
            profile.total_bytes
        );
        assert_eq!(profile.sections.len(), 5);
        assert_eq!(profile.idle_context_tokens, 0);
        assert_eq!(profile.heaviest_shards.len(), 3);
        assert_eq!(profile.heaviest_tools.len(), 3);
        assert!(profile.heaviest_shards[0].bytes >= profile.heaviest_shards[1].bytes);
        assert!(profile.heaviest_tools[0].total_bytes >= profile.heaviest_tools[1].total_bytes);
        assert_eq!(profile.headroom.reclaimable_bytes, 0);
    }
}
