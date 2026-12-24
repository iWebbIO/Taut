use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("taut_vector_audit_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn vector_audit_checks_inter_node_cosine_separation_margin() {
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
            "2.5.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let out = Command::new(bin)
        .args([
            "vector-audit",
            bundle.to_str().unwrap(),
            "--min-separation",
            "0.05",
            "--json",
        ])
        .output()
        .expect("vector-audit");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"collision_count\":0"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    // Demanding an impossible separation margin (> 1.99) triggers collision failure
    let strict = Command::new(bin)
        .args([
            "vector-audit",
            bundle.to_str().unwrap(),
            "--min-separation",
            "1.99",
            "--json",
        ])
        .output()
        .expect("vector-audit strict");
    assert!(!strict.status.success());
    let stderr = String::from_utf8(strict.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));

    let _ = fs::remove_dir_all(&dir);
}
