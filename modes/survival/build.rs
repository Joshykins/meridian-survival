//! The link arguments the script host needs of the module, set here rather than in
//! a `.cargo/config.toml` so the build is the same from any directory
//! (`cargo build --manifest-path modes/survival/Cargo.toml ...` from the tree's
//! root reads no config of this crate's):
//!
//! - `--export=__stack_pointer`: the host snapshots the module's exported globals,
//!   and the stack pointer is state a restored instance must carry on from;
//! - `-zstack-size=262144`: a 256 KiB stack, a quarter of the default megabyte, so
//!   the module starts with fewer memory pages to snapshot and hash each tick.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_TARGET_ARCH").is_some_and(|arch| arch == "wasm32") {
        println!("cargo:rustc-cdylib-link-arg=--export=__stack_pointer");
        println!("cargo:rustc-cdylib-link-arg=-zstack-size=262144");
    }
}
