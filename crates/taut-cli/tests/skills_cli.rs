use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_skills_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn skills_lists_and_filters_compiled_skills() {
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
            "2.8.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    let all = Command::new(bin)
        .args(["skills", bundle.to_str().unwrap(), "--json"])
        .output()
        .expect("skills all");
    assert!(all.status.success());
    let all_str = String::from_utf8(all.stdout).expect("utf8");
    assert!(all_str.contains("\"total_skills\":2"));
    assert!(all_str.contains("\"idle_context_tokens\":0"));

    let filtered = Command::new(bin)
        .args([
            "skills",
            bundle.to_str().unwrap(),
            "--filter",
            "billing",
            "--json",
        ])
        .output()
        .expect("skills filtered");
    assert!(filtered.status.success());
    let filtered_str = String::from_utf8(filtered.stdout).expect("utf8");
    assert!(filtered_str.contains("\"matched_count\":1"));

    let _ = fs::remove_dir_all(&dir);
}
