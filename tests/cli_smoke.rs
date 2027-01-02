use std::process::Command;

#[test]
fn exits_with_code_2_on_invalid_cli_flag() {
    let output = Command::new(env!("CARGO_BIN_EXE_ucap"))
        .arg("--unknown-flag")
        .output()
        .expect("failed to execute ucap binary");

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Usage: ucap"),
        "unexpected stderr: {stderr}"
    );
}

#[test]
fn exits_with_code_1_when_models_missing() {
    let output = Command::new(env!("CARGO_BIN_EXE_ucap"))
        .args(["--asr", "missing.tzf", "--vad", "missing.onnx"])
        .output()
        .expect("failed to execute ucap binary");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Model files not found."),
        "unexpected stderr: {stderr}"
    );
}
