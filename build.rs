//! Builds the small C library that times waits inside native programs.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/waitlib.c");
    let out = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR") + "/waitlib.so";
    let compiler = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let status = Command::new(&compiler)
        .args(["-O2", "-shared", "-fPIC", "-fexceptions", "-Wall", "src/waitlib.c", "-o", &out, "-ldl", "-lpthread"])
        .status();
    assert!(status.is_ok_and(|s| s.success()), "{compiler} could not build src/waitlib.c");
}
