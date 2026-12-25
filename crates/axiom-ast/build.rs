//! Names this version of the parsers, for the indexes they make.
//!
//! An index holds what the parsers saw, so it is out of date when they change as
//! much as when a file does. The name is a hash of this crate's source and not a
//! number somebody has to remember to raise.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=build.rs");

    let mut files: Vec<PathBuf> = std::fs::read_dir("src")
        .expect("list src")
        .map(|entry| entry.expect("an entry of src").path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();

    // FNV-1a. It has to tell versions apart and withstand nobody.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for file in files {
        let text = std::fs::read(&file).expect("read the source");
        // Git writes the same file with either line ending.
        for byte in text.into_iter().filter(|byte| *byte != b'\r') {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    println!("cargo:rustc-env=AXIOM_PARSERS={hash:016x}");
}
