#![expect(clippy::expect_used, reason = "integration tests assert by panicking")]

use assert_cmd::Command;
use predicates::prelude::*;

fn plugin() -> Command {
    Command::cargo_bin("kubectl-nodes").expect("plugin binary")
}

#[test]
fn help_lists_flags() {
    plugin()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("--output"))
        .stdout(predicate::str::contains("--selector"))
        .stdout(predicate::str::contains("--group-by"))
        .stdout(predicate::str::contains("--include-extended"))
        .stdout(predicate::str::contains("--no-dra"));
}

#[test]
fn version_is_available() {
    plugin()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("kubectl-nodes"));
}

#[test]
fn invalid_output_format_is_usage_error() {
    plugin()
        .args(["-o", "bogus"])
        .assert()
        .failure()
        .code(2)
        .stderr(predicate::str::contains("invalid value"));
}

#[test]
fn invalid_group_by_is_usage_error() {
    plugin()
        .args(["--group-by", "driver,wat"])
        .assert()
        .failure()
        .code(2)
        .stderr(predicate::str::contains("unsupported group key"));
}

#[test]
fn unknown_flag_is_usage_error() {
    plugin()
        .arg("--definitely-not-a-flag")
        .assert()
        .failure()
        .code(2);
}

#[test]
fn missing_kubeconfig_is_runtime_error() {
    plugin()
        .args(["--kubeconfig", "/definitely/missing/kubeconfig"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains(
            "failed to load Kubernetes configuration",
        ));
}
