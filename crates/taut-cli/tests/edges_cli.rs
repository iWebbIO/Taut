use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_edges_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn edges_exports_csv_and_json_deterministically() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "3.4.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let csv = Command::new(bin)
        .args(["edges", bundle.to_str().unwrap(), "--format", "csv"])
        .output()
        .expect("edges csv");
    assert!(csv.status.success());
    let csv_out = String::from_utf8(csv.stdout).expect("utf8");
    assert!(csv_out.starts_with("from_node,edge_index,target_kind,target_node_id,condition"));

    let json = Command::new(bin)
        .args(["edges", bundle.to_str().unwrap(), "--format", "json"])
        .output()
        .expect("edges json");
    assert!(json.status.success());
    let json_out = String::from_utf8(json.stdout).expect("utf8");
    assert!(json_out.contains("\"idle_context_tokens\":0"));
    assert!(json_out.contains("\"edges\":["));

    let _ = fs::remove_dir_all(&dir);
}
