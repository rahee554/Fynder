use std::process::Command;

/// Puts the compiler that built the harness into the binary, for the result file.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = Command::new(rustc).arg("-V").output().ok();
    let version = version.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    println!("cargo:rustc-env=BENCH_RUSTC={}", version.unwrap_or_else(|| "unknown".into()));
}
