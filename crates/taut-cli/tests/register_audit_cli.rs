use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "taut_register_audit_{label}_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn register_audit_reports_clean_or_strict_warnings_on_compiled_bundle() {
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
            "2.1.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    // Default (non-strict) JSON audit succeeds when no READ_NEVER_WRITTEN errors exist
    let ok = Command::new(bin)
        .args(["register-audit", bundle.to_str().unwrap(), "--json"])
        .output()
        .expect("register-audit ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"error_count\":0"));
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    // Text mode also succeeds
    let txt = Command::new(bin)
        .args(["register-audit", bundle.to_str().unwrap()])
        .output()
        .expect("register-audit text");
    assert!(txt.status.success());
    let text_out = String::from_utf8(txt.stdout).expect("utf8");
    assert!(text_out.contains("taut register-audit: workspace-ops v2.1.0"));

    let _ = fs::remove_dir_all(&dir);
}
