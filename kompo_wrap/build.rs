//! Tells the crate whether this compiler can define C-variadic functions.
//!
//! `open` and `openat` are variadic in C and have to be defined that way, but
//! Rust only allows it since 1.99. kompo builds this crate with whatever cargo
//! the user has, which is often older than that.

use std::process::Command;

const FIRST_MINOR_WITH_C_VARIADIC: u32 = 99;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(has_c_variadic)");

    if rustc_minor().is_some_and(|minor| minor >= FIRST_MINOR_WITH_C_VARIADIC) {
        println!("cargo::rustc-cfg=has_c_variadic");
    }
}

fn rustc_minor() -> Option<u32> {
    let output = Command::new(std::env::var_os("RUSTC")?)
        .arg("--version")
        .output()
        .ok()?;

    String::from_utf8(output.stdout)
        .ok()?
        .split('.')
        .nth(1)?
        .parse()
        .ok()
}
