use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn invalid_public_search_argument_exits_without_writing_front() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after epoch")
        .as_nanos();
    let output_path = std::env::temp_dir().join(format!(
        "gdmm-invalid-argument-{}-{nonce}.json",
        std::process::id()
    ));
    assert!(!output_path.exists());

    let output = Command::new(env!("CARGO_BIN_EXE_gd-cli"))
        .args(["search", "2", "5", "--not-a-real-option", "--front"])
        .arg(&output_path)
        .output()
        .expect("gd-cli binary starts");

    assert!(!output.status.success());
    assert!(!output_path.exists());
}
