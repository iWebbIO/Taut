#![forbid(unsafe_code)]
#![deny(warnings)]

use std::process::Command;

#[test]
fn cli_bench_human_and_json_reports_pass() {
    let human = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["bench", "--skills", "12", "--iterations", "50"])
        .output()
        .expect("run taut bench");
    assert!(
        human.status.success(),
        "bench failed: {}",
        String::from_utf8_lossy(&human.stderr)
    );
    let stdout = String::from_utf8(human.stdout).expect("utf8");
    assert!(stdout.contains("TAUT BENCHMARK REPORT (12 compiled skills)"));
    assert!(stdout.contains("accuracy 100.0%"));
    assert!(stdout.contains("100.0% idle reduction"));

    let json = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["bench", "--skills", "12", "--iterations", "30", "--json"])
        .output()
        .expect("run taut bench --json");
    assert!(
        json.status.success(),
        "bench --json failed: {}",
        String::from_utf8_lossy(&json.stderr)
    );
    let json_stdout = String::from_utf8(json.stdout).expect("utf8");
    assert!(json_stdout.contains(r#""skill_count":12"#));
    assert!(json_stdout.contains(r#""taut_idle_tokens":0"#));
    assert!(json_stdout.contains(r#""taut_routing_tokens":0"#));
    assert!(json_stdout.contains(r#""routing_accuracy_pct":100.00"#));
}
