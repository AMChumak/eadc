use std::{path::PathBuf, process::Command};
fn git(args: &[&str]) -> String {
    let output = Command::new("git").args(args).output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
fn main() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("memory.x"), include_bytes!("memory.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!(
        "cargo:rustc-env=FIRMWARE_COMMIT={}",
        git(&["rev-parse", "HEAD"])
    );
    println!(
        "cargo:rustc-env=FIRMWARE_DIRTY={}",
        !git(&["status", "--porcelain"]).is_empty()
    );
    for path in [
        "src",
        "build.rs",
        "Cargo.toml",
        "Cargo.lock",
        "memory.x",
        "../../crates/usb-bench-protocol/src",
        "../../crates/protocol/src",
        "../../.git/HEAD",
        "../../.git/index",
        "../../.git/refs/heads",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
}
