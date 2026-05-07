use assert_cmd::Command;
use predicates::prelude::*;

#[test]
fn requires_bucket_argument() {
    let mut command = Command::cargo_bin("s3-fzf").expect("binary should build");

    command
        .assert()
        .failure()
        .stderr(predicate::str::contains("--bucket"));
}
