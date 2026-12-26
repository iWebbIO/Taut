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
    let dir = std::env::temp_dir().join(format!("taut_cli_check_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_check_validates_reference_manifests_and_catches_strict_warnings_and_collisions() {
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let incident = examples.join("incident_triage.taut.toml");
    let billing = examples.join("billing_refund.taut.toml");
    let release = examples.join("git_release.taut.toml");

    // 1. All 3 reference manifests pass in --strict mode (human output)
    let ok = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "check",
            incident.to_str().expect("incident"),
            billing.to_str().expect("billing"),
            release.to_str().expect("release"),
            "--strict",
        ])
        .output()
        .expect("run taut check");
    assert!(
        ok.status.success(),
        "expected clean check, got stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let ok_stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(ok_stdout.contains("TAUT CHECK: PASS (3 file(s), 3 skill(s), 0 error(s), 0 warning(s)"));

    // 2. JSON output on reference manifests
    let json = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "check",
            incident.to_str().expect("incident"),
            billing.to_str().expect("billing"),
            "--json",
        ])
        .output()
        .expect("run taut check --json");
    assert!(json.status.success());
    let json_stdout = String::from_utf8(json.stdout).expect("utf8");
    assert!(json_stdout.contains(r#""passed":true"#));
    assert!(json_stdout.contains(r#""files_checked":2"#));
    assert!(json_stdout.contains(r#""idle_context_tokens":0"#));

    // 3. Manifest with an unused shard passes default check, fails --strict
    let dir = temp_dir("strict");
    let warn_manifest = dir.join("warn.taut.toml");
    fs::write(
        &warn_manifest,
        r#"
[skill]
name = "warn_skill"
version = "0.1.0"
entry_node = "step1"

[[shards]]
id = "s_main"
tokens = 36
prompt = "Inspect the service metrics using the scoped read tool and write only the summarized status register without retaining raw payloads in context."

[[shards]]
id = "s_extra"
minimal_guard = true
prompt = "Unused guard."

[[tools]]
name = "svc::read"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "step1"
shard = "s_main"
tools = ["svc::read"]
register_writes = ["status"]

max_retries = 1
min_confidence = 0.60
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"

[[triggers]]
phrase = "inspect service health metrics"
target_node = "step1"
min_confidence = 0.55
priority = 10
"#,
    )
    .expect("write warn manifest");

    let non_strict = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["check", warn_manifest.to_str().expect("warn path")])
        .output()
        .expect("check non-strict");
    assert!(non_strict.status.success());
    let ns_out = String::from_utf8(non_strict.stdout).expect("utf8");
    assert!(ns_out.contains("TAUT CHECK: PASS"));
    assert!(ns_out.contains("UnusedShard"));

    let strict_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "check",
            warn_manifest.to_str().expect("warn path"),
            "--strict",
            "--json",
        ])
        .output()
        .expect("check strict");
    assert!(!strict_fail.status.success());
    let sf_err = String::from_utf8(strict_fail.stderr).expect("utf8");
    assert!(sf_err.contains(r#""passed":false"#));
    assert!(sf_err.contains("UnusedShard"));

    // 4. Malformed manifest fails cleanly with ParseError
    let bad_manifest = dir.join("bad.taut.toml");
    fs::write(&bad_manifest, "[skill\nname = \"broken\"").expect("write bad");
    let bad_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["check", bad_manifest.to_str().expect("bad path")])
        .output()
        .expect("check bad");
    assert!(!bad_out.status.success());
    let bad_err = String::from_utf8(bad_out.stderr).expect("utf8");
    assert!(bad_err.contains("ParseError"));

    let _ = fs::remove_dir_all(&dir);
}
