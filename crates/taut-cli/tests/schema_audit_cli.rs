use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("taut_schema_audit_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn compile_example_bundle(out_path: &Path) {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let examples = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("examples/multi-skill");

    let status = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            examples
                .join("incident_triage.taut.toml")
                .to_str()
                .expect("utf8"),
            examples
                .join("billing_refund.taut.toml")
                .to_str()
                .expect("utf8"),
            examples
                .join("git_release.taut.toml")
                .to_str()
                .expect("utf8"),
            "-o",
            out_path.to_str().expect("utf8"),
            "--name",
            "workspace-ops",
            "--version",
            "1.3.0",
        ])
        .status()
        .expect("run taut compile");
    assert!(status.success(), "taut compile must succeed");
}

#[test]
fn schema_audit_passes_example_bundle_in_text_and_json() {
    let dir = temp_dir("pass");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    let out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "schema-audit",
            bundle_path.to_str().expect("utf8"),
            "--require-required-fields",
            "--strict",
            "--json",
        ])
        .output()
        .expect("run taut schema-audit");
    assert!(
        out.status.success(),
        "schema-audit must pass: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = String::from_utf8(out.stdout).expect("utf8");
    assert!(json.contains("\"passed\":true"));
    assert!(json.contains("\"total_tools\":5"));
    assert!(json.contains("\"error_count\":0"));
    assert!(json.contains("\"warning_count\":0"));
    assert!(json.contains("\"idle_context_tokens\":0"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn schema_audit_fails_on_oversized_schema_or_forbidden_side_effect() {
    let dir = temp_dir("fail");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    // 1. Tight byte cap should fail
    let cap_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "schema-audit",
            bundle_path.to_str().expect("utf8"),
            "--max-schema-bytes",
            "32",
            "--json",
        ])
        .output()
        .expect("run taut schema-audit cap fail");
    assert!(
        !cap_fail.status.success(),
        "oversized schema must fail CI gate"
    );
    let cap_err = String::from_utf8(cap_fail.stderr).expect("utf8");
    assert!(cap_err.contains("SCHEMA_BYTES_EXCEEDED"));

    // 2. Forbid external_irreversible should fail
    let se_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "schema-audit",
            bundle_path.to_str().expect("utf8"),
            "--forbid-side-effect",
            "external_irreversible",
        ])
        .output()
        .expect("run taut schema-audit side-effect fail");
    assert!(
        !se_fail.status.success(),
        "forbidden side-effect must fail CI gate"
    );
    let se_err = String::from_utf8(se_fail.stderr).expect("utf8");
    assert!(se_err.contains("FORBIDDEN_SIDE_EFFECT"));

    let _ = fs::remove_dir_all(&dir);
}
