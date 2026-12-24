use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("taut_orphan_audit_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn orphan_audit_passes_strict_on_clean_compiled_bundle() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "2.6.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let out = Command::new(bin)
        .args([
            "orphan-audit",
            bundle.to_str().unwrap(),
            "--strict",
            "--json",
        ])
        .output()
        .expect("orphan-audit");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"total_orphans\":0"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    let _ = fs::remove_dir_all(&dir);
}
