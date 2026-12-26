#![forbid(unsafe_code)]
#![deny(warnings)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("taut_cli_migrate_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_migrate_analyzes_legacy_skill_md_and_scaffolds_compilable_manifest() {
    let dir = temp_dir("skillmd");
    let skill_md_path = dir.join("SKILL.md");
    let tools_json_path = dir.join("tools.json");
    let out_manifest = dir.join("migrated.taut.toml");
    let out_bundle = dir.join("migrated.taut");

    let skill_md = "\
---
name: Support Triage
description: Triage incoming customer support tickets and check order status
---

# Support Triage Runbook

When a customer submits a ticket, always inspect their order history, verify billing status,
check recent shipment events, and prepare a concise escalation summary. Never dump raw JSON
API payloads into the conversation context when transitioning between workflow steps.
Repeat these checks across every regional fulfillment center before escalating to tier two.
";
    let tools_json = r#"[
        {"name": "lookup_order", "parameters": {"type": "object"}},
        {"name": "check_shipment", "parameters": {"type": "object"}},
        {"name": "fetch_billing", "parameters": {"type": "object"}},
        {"name": "escalate_tier2", "parameters": {"type": "object"}}
    ]"#;
    fs::write(&skill_md_path, skill_md).expect("write SKILL.md");
    fs::write(&tools_json_path, tools_json).expect("write tools.json");

    let migrate = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "migrate",
            skill_md_path.to_str().expect("skill_md"),
            "--tools",
            tools_json_path.to_str().expect("tools"),
            "-o",
            out_manifest.to_str().expect("out_manifest"),
            "--json",
        ])
        .output()
        .expect("migrate");
    assert!(
        migrate.status.success(),
        "migrate failed: {}",
        String::from_utf8_lossy(&migrate.stderr)
    );
    let mig_out = String::from_utf8(migrate.stdout).expect("utf8");
    assert!(mig_out.contains(r#""skill_name":"support_triage""#));
    assert!(mig_out.contains(r#""taut_idle_tokens":0"#));
    assert!(mig_out.contains(r#""idle_reduction_pct":100.00"#));
    assert!(mig_out.contains("exceeds max 3 tools/node"));
    assert!(out_manifest.exists());

    // Generated manifest must pass `taut check --strict` and `taut compile` immediately
    let check = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "check",
            out_manifest.to_str().expect("manifest"),
            "--strict",
        ])
        .output()
        .expect("check");
    assert!(
        check.status.success(),
        "strict check failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            out_manifest.to_str().expect("manifest"),
            "-o",
            out_bundle.to_str().expect("bundle"),
            "--name",
            "support-triage",
            "--version",
            "0.5.0",
        ])
        .output()
        .expect("compile");
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    assert!(out_bundle.exists());

    let _ = fs::remove_dir_all(&dir);
}
