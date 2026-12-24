//! The minimum Rust version this workspace states is one it builds on.
//!
//! `Cargo.toml` and the README said 1.85, the release that stabilised edition
//! 2024. That was the floor of this repository's own source and not of what it
//! links: wasmtime 48 already needed 1.95, so anyone who believed the badge got
//! a build that fails inside a dependency, naming a crate they never chose. The
//! stated version is what cargo checks first, so stating the real one turns
//! that into an error that says which toolchain to install.
//!
//! The number is derived from the dependency graph and the two statements are
//! checked against it, so a bump that raises the floor has to say so.

use std::path::Path;
use std::process::Command;

fn version(text: &str) -> (u64, u64) {
    let mut parts = text.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}

#[test]
fn the_stated_minimum_rust_version_is_what_the_dependencies_need() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the workspace root");

    // The host only. Its packages are on disk because this test was just built
    // from them; asking about every platform would need the network.
    let rustc = Command::new("rustc").arg("-vV").output().expect("rustc");
    let rustc = String::from_utf8_lossy(&rustc.stdout).into_owned();
    let host = rustc
        .lines()
        .find_map(|l| l.strip_prefix("host: "))
        .expect("rustc names its host");

    let out = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--locked", "--offline"])
        .args(["--filter-platform", host])
        .current_dir(&root)
        .output()
        .expect("cargo metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&out.stdout).expect("metadata");
    let packages = metadata["packages"].as_array().expect("packages");

    let (needed, by) = packages
        .iter()
        .filter(|p| !p["source"].is_null())
        .filter_map(|p| Some((version(p["rust_version"].as_str()?), p["name"].as_str()?)))
        .max()
        .expect("at least one dependency states a rust-version");
    let stated = packages
        .iter()
        .filter(|p| p["source"].is_null())
        .map(|p| version(p["rust_version"].as_str().expect("every member states one")))
        .min()
        .expect("the workspace has members");

    assert!(
        stated >= needed,
        "the workspace states rust-version {}.{}, and {by} needs {}.{}",
        stated.0,
        stated.1,
        needed.0,
        needed.1
    );

    let readme = std::fs::read_to_string(root.join("README.md")).expect("README.md");
    let msrv = format!("MSRV {}.{}", stated.0, stated.1);
    assert!(
        readme.contains(&msrv),
        "the README does not say {msrv}, which is what Cargo.toml states"
    );
}
