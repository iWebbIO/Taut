use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn taut_bin() -> &'static str {
    env!("CARGO_BIN_EXE_taut")
}

fn temp_file(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!("taut_cli_fmt_{nanos}_{name}"))
}

#[test]
fn cli_fmt_formats_checks_writes_and_sorts_manifests() {
    let path = temp_file("workflow.taut.toml");
    let messy = r#"
[[nodes]]
id = "step_b"
shard = "shard_b"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"

[[nodes]]
id = "step_a"
shard = "shard_a"
tools = ["tool_b", "tool_a"]

[[nodes.transitions]]
priority = 2
condition = "tool_failure"
target = "escape_hatch"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:step_b"

[[tools]]
name = "tool_b"
side_effect = "read_only"
schema = "{\"type\":\"object\"}"

[[tools]]
name = "tool_a"
side_effect = "read_only"
schema = '{"type":"object"}'

[[shards]]
id = "shard_b"
tokens = 32
prompt = "Finalize workflow step B and emit concise structured completion fields to state registers."

[[shards]]
id = "shard_a"
tokens = 32
prompt = "Execute workflow step A using scoped tools and store verified fields in state registers."

[[triggers]]
phrase = "run workflow automation"
target_node = "step_a"
min_confidence = 0.5
priority = 10

[skill]
name = "workflow_demo"
version = "0.1.0"
entry_node = "step_a"
"#;

    fs::write(&path, messy).expect("write messy manifest");

    // 1. Default stdout mode returns canonical manifest without touching file
    let stdout_run = Command::new(taut_bin())
        .args(["fmt", path.to_str().expect("utf8 path")])
        .output()
        .expect("run taut fmt");
    assert!(
        stdout_run.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&stdout_run.stderr)
    );
    let stdout_text = String::from_utf8_lossy(&stdout_run.stdout);
    assert!(stdout_text.starts_with("[skill]\nname = \"workflow_demo\"\n"));
    assert!(stdout_text.contains("schema = '{\"type\":\"object\"}'"));

    // 2. --check fails before --write
    let check_fail = Command::new(taut_bin())
        .args([
            "fmt",
            path.to_str().expect("utf8 path"),
            "--check",
            "--sort",
        ])
        .output()
        .expect("run taut fmt --check");
    assert!(!check_fail.status.success());

    // 3. --write --sort formats in place
    let write_ok = Command::new(taut_bin())
        .args([
            "fmt",
            path.to_str().expect("utf8 path"),
            "--write",
            "--sort",
            "--json",
        ])
        .output()
        .expect("run taut fmt --write");
    assert!(
        write_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&write_ok.stderr)
    );
    let write_json = String::from_utf8_lossy(&write_ok.stdout);
    assert!(write_json.contains("\"mode\":\"write\""));
    assert!(write_json.contains("\"sort\":true"));
    assert!(write_json.contains("\"changed\":1"));

    // 4. --check --sort passes after --write
    let check_pass = Command::new(taut_bin())
        .args([
            "fmt",
            path.to_str().expect("utf8 path"),
            "--check",
            "--sort",
            "--json",
        ])
        .output()
        .expect("run taut fmt --check after write");
    assert!(
        check_pass.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&check_pass.stderr)
    );
    let check_json = String::from_utf8_lossy(&check_pass.stdout);
    assert!(check_json.contains("\"ok\":true"));
    assert!(check_json.contains("\"changed\":0"));

    // 5. Formatted manifest still passes `taut check --strict`
    let lint_ok = Command::new(taut_bin())
        .args(["check", path.to_str().expect("utf8 path"), "--strict"])
        .output()
        .expect("run taut check --strict");
    assert!(
        lint_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&lint_ok.stderr)
    );

    let _ = fs::remove_file(&path);
}
