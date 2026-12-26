use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("taut_trace_stats_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn compile_example_bundle(out_path: &Path) {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let examples = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("examples/multi-skill");

    let status = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            examples
                .join("incident_triage.taut.toml")
                .to_str()
                .expect("utf8"),
            examples
                .join("billing_refund.taut.toml")
                .to_str()
                .expect("utf8"),
            examples
                .join("git_release.taut.toml")
                .to_str()
                .expect("utf8"),
            "-o",
            out_path.to_str().expect("utf8"),
            "--name",
            "workspace-ops",
            "--version",
            "1.2.0",
        ])
        .status()
        .expect("run taut compile");
    assert!(status.success(), "taut compile must succeed");
}

#[test]
fn trace_stats_aggregates_multiple_ndjson_traces_with_bundle_resolution() {
    let dir = temp_dir("aggregate");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    let t1 = dir.join("incident.ndjson");
    let t2 = dir.join("refund.ndjson");
    let t3 = dir.join("refund_blocked.ndjson");

    // Run 3 turns to generate real NDJSON execution traces
    for (query, trace_out, deny) in [
        (
            "investigate production database outage and check cluster error logs",
            &t1,
            None,
        ),
        (
            "refund customer billing invoice and reverse duplicate stripe charge",
            &t2,
            None,
        ),
        (
            "what is the weather forecast on mars tomorrow morning",
            &t3,
            None,
        ),
    ] {
        let mut args = vec![
            "run",
            bundle_path.to_str().expect("utf8"),
            "--query",
            query,
            "--trace-out",
            trace_out.to_str().expect("utf8"),
        ];
        if let Some(cls) = deny {
            args.extend(["--deny-side-effect", cls]);
        }
        let status = Command::new(env!("CARGO_BIN_EXE_taut"))
            .args(&args)
            .status()
            .expect("run taut run");
        assert!(status.success(), "taut run must succeed for {query}");
    }

    // 1. JSON output with --bundle resolving tool names & side-effect classes
    let json_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "trace-stats",
            t1.to_str().expect("utf8"),
            t2.to_str().expect("utf8"),
            t3.to_str().expect("utf8"),
            "--bundle",
            bundle_path.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run trace-stats json");
    assert!(
        json_out.status.success(),
        "trace-stats json failed: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let json_text = String::from_utf8(json_out.stdout).expect("utf8");
    assert!(json_text.contains("\"trace_count\": 3"));
    assert!(json_text.contains("\"idle_context_tokens\": 0"));
    assert!(json_text.contains("\"routing_llm_tokens\": 0"));
    assert!(json_text.contains("\"bundle_name\": \"workspace-ops\""));
    assert!(json_text.contains("\"read_only\""));
    assert!(json_text.contains("\"completed_turns\": 2"));
    assert!(json_text.contains("\"escalated_turns\": 1"));
    assert!(json_text.contains("\"external_irreversible\": 1"));

    // 2. Markdown output written via -o
    let md_path = dir.join("summary.md");
    let md_out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "trace-stats",
            t1.to_str().expect("utf8"),
            t2.to_str().expect("utf8"),
            "--bundle",
            bundle_path.to_str().expect("utf8"),
            "--format",
            "markdown",
            "-o",
            md_path.to_str().expect("utf8"),
        ])
        .output()
        .expect("run trace-stats markdown");
    assert!(md_out.status.success());
    let md_text = fs::read_to_string(&md_path).expect("read markdown");
    assert!(md_text.contains("# Taut Execution Trace Summary"));
    assert!(md_text.contains("| Traces Aggregated | 2 |"));
    assert!(md_text.contains("## Tool Usage & Side-Effect Frequency"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn trace_stats_rejects_malformed_ndjson() {
    let dir = temp_dir("bad_ndjson");
    let bad = dir.join("corrupt.ndjson");
    fs::write(&bad, "not valid json\n").expect("write bad trace");

    let out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["trace-stats", bad.to_str().expect("utf8")])
        .output()
        .expect("run trace-stats on bad file");
    assert!(!out.status.success());
    let stderr = String::from_utf8(out.stderr).expect("utf8");
    assert!(stderr.contains("failed to parse trace"));

    let _ = fs::remove_dir_all(&dir);
}
