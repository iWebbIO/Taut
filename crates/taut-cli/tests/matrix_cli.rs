use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_matrix_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn matrix_exports_markdown_csv_and_json_incidence_tables() {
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

    let md = Command::new(bin)
        .args(["matrix", bundle.to_str().unwrap(), "--format", "markdown"])
        .output()
        .expect("matrix md");
    assert!(md.status.success());
    let md_str = String::from_utf8(md.stdout).expect("utf8");
    assert!(md_str.contains("| Node | Shard | Tokens | Out |"));
    assert!(md_str.contains("idle_context_tokens: 0"));

    let csv = Command::new(bin)
        .args(["matrix", bundle.to_str().unwrap(), "--format", "csv"])
        .output()
        .expect("matrix csv");
    assert!(csv.status.success());
    let csv_str = String::from_utf8(csv.stdout).expect("utf8");
    assert!(csv_str.starts_with("node_id,shard_id,shard_tokens,transitions_out"));

    let json = Command::new(bin)
        .args(["matrix", bundle.to_str().unwrap(), "--format", "json"])
        .output()
        .expect("matrix json");
    assert!(json.status.success());
    let json_str = String::from_utf8(json.stdout).expect("utf8");
    assert!(json_str.contains("\"idle_context_tokens\":0"));

    let _ = fs::remove_dir_all(&dir);
}
