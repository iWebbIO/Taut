use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("taut_trace_assert_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn trace_assert_validates_passing_and_failing_slas() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let bundle = dir.join("workspace-ops.taut");
    let trace_file = dir.join("run.ndjson");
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
            "1.7.0",
            "-o",
            bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile")
        .success());

    assert!(Command::new(bin)
        .args([
            "run",
            bundle.to_str().unwrap(),
            "--query",
            "refund customer billing invoice and reverse duplicate stripe charge",
            "--trace-out",
            trace_file.to_str().unwrap(),
        ])
        .status()
        .expect("run")
        .success());

    // Passing SLA assertions
    let pass = Command::new(bin)
        .args([
            "trace-assert",
            trace_file.to_str().unwrap(),
            "--max-prompt-tokens",
            "500",
            "--max-steps",
            "4",
            "--forbid-escape",
            "--forbid-policy-block",
            "--require-completed",
            "--json",
        ])
        .output()
        .expect("trace-assert pass");
    assert!(pass.status.success());
    let stdout = String::from_utf8(pass.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));
    assert!(stdout.contains("\"routing_llm_tokens\":0"));

    // Failing tight token ceiling
    let fail = Command::new(bin)
        .args([
            "trace-assert",
            trace_file.to_str().unwrap(),
            "--max-prompt-tokens",
            "1",
            "--json",
        ])
        .output()
        .expect("trace-assert fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));
    assert!(stderr.contains("--max-prompt-tokens 1"));

    let _ = fs::remove_dir_all(&dir);
}
