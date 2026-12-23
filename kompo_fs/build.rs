use std::env;
use std::fs;
use std::path::Path;

fn main() {
    // kompo looks for the version beside the static libraries, in target/release,
    // and cargo has no variable for that directory. OUT_DIR is below its `build`
    // directory, but how far below depends on the version of cargo.
    let out_dir = env::var("OUT_DIR").unwrap();
    let target_dir = Path::new(&out_dir)
        .ancestors()
        .find(|dir| dir.ends_with("build"))
        .and_then(Path::parent)
        .expect("Failed to find target directory");

    // Write KOMPO_VFS_VERSION file to target/release (or target/debug)
    let version = env!("CARGO_PKG_VERSION");
    fs::write(target_dir.join("KOMPO_VFS_VERSION"), version)
        .expect("Failed to write KOMPO_VFS_VERSION file");

    // Rerun if Cargo.toml changes
    println!("cargo:rerun-if-changed=Cargo.toml");

    // Link zlib for compression support
    // On macOS, zlib is available as a system library
    // On Linux, it's typically available as libz
    // In the final binary, this will use Ruby's statically linked zlib
    println!("cargo:rustc-link-lib=z");
}
