use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_doc_gen_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn doc_gen_emits_deterministic_markdown_spec_card() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let spec_out = dir.join("SPEC_CARD.md");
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
            "2.2.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    // Stdout mode
    let stdout_res = Command::new(bin)
        .args(["doc-gen", bundle.to_str().unwrap()])
        .output()
        .expect("doc-gen stdout");
    assert!(stdout_res.status.success());
    let md_stdout = String::from_utf8(stdout_res.stdout).expect("utf8");
    assert!(md_stdout.contains("# workspace-ops v2.2.0"));
    assert!(md_stdout.contains("## Bundle Overview"));
    assert!(md_stdout.contains("0 tokens (invariant: 0)"));
    assert!(md_stdout.contains("## Tool Contracts"));
    assert!(md_stdout.contains("## State-Machine Nodes"));

    // File output mode
    let file_res = Command::new(bin)
        .args([
            "doc-gen",
            bundle.to_str().unwrap(),
            "-o",
            spec_out.to_str().unwrap(),
        ])
        .output()
        .expect("doc-gen file");
    assert!(file_res.status.success());
    let md_file = fs::read_to_string(&spec_out).expect("read spec card");
    assert_eq!(md_stdout.trim(), md_file.trim());

    let _ = fs::remove_dir_all(&dir);
}
