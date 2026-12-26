//! A scan indexes the codebase, not its vendored dependencies.
//!
//! The walk skipped `target`, `node_modules`, `build` and `dist`. A Python
//! project's `venv` and `__pycache__`, and a vendored `vendor` tree, went
//! straight into the symbol graph and the trigram store, burying the real
//! symbols under copies of libraries nobody is changing.

use axiom_ast::AstIndex;

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "axiom_skip_{tag}_{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

#[test]
fn vendored_and_cache_directories_are_not_indexed() {
    let root = tmp("root");
    std::fs::write(root.join("app.py"), "def mine():\n    return 1\n").unwrap();

    for dir in ["venv", "__pycache__", "vendor", "node_modules"] {
        let d = root.join(dir);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("theirs.py"), "def vendored():\n    return 2\n").unwrap();
    }
    // `src/bin` must still be scanned: it is real Rust source, not a build dir,
    // so the skip list must not match a bare `bin`.
    let bin = root.join("src").join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("tool.rs"), "fn helper_in_bin() {}\n").unwrap();

    let index = AstIndex::new();
    index.scan_directory(&root).expect("scan");
    let symbols = index.symbol_paths();

    assert!(
        symbols.iter().any(|s| s.contains("mine")),
        "the project's own symbol is missing: {symbols:?}"
    );
    assert!(
        symbols.iter().any(|s| s.contains("helper_in_bin")),
        "src/bin is real source and must be indexed: {symbols:?}"
    );
    assert!(
        !symbols.iter().any(|s| s.contains("vendored")),
        "a vendored directory was indexed: {symbols:?}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

fn write(root: &std::path::Path, name: &str, text: &str) {
    let file = root.join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// The symbols a scan of `root` finds, by their last part, sorted.
fn found(root: &std::path::Path) -> Vec<String> {
    let index = AstIndex::new();
    index.scan_directory(root).expect("scan");
    let mut names: Vec<String> = index
        .symbol_paths()
        .iter()
        .map(|s| s.rsplit("::").next().unwrap().to_string())
        .collect();
    names.sort();
    names
}

/// `SKIP_DIRS` names the directories every project has. What else is not source
/// is something each project already writes down.
#[test]
fn what_the_project_ignores_is_not_indexed() {
    let root = tmp("ignored");
    write(&root, ".gitignore", "/out/\n*.gen.py\n!kept.gen.py\n");
    write(&root, "app.py", "def app(): pass\n");
    write(&root, "kept.gen.py", "def kept(): pass\n");
    write(&root, "made.gen.py", "def made(): pass\n");
    write(&root, "out/copy.py", "def copy(): pass\n");
    write(&root, "lib/out/real.py", "def real(): pass\n");
    write(&root, "lib/.gitignore", "local.py\n");
    write(&root, "lib/local.py", "def local(): pass\n");
    assert_eq!(found(&root), ["app", "kept", "real"]);

    // A subtree is ignored by the same rules when it is scanned by itself.
    write(&root, "lib/part.gen.py", "def part(): pass\n");
    assert_eq!(found(&root.join("lib")), ["real"]);

    // `.ignore` has the last word, for source that git does not keep.
    write(&root, ".ignore", "!made.gen.py\n");
    assert_eq!(found(&root), ["app", "kept", "made", "real"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// `build` in `src` is a module or a package. What a tool writes there is beside the file
/// that it was told by.
#[test]
fn a_source_directory_can_have_the_name_of_an_output_directory() {
    let root = tmp("named");
    for source in [
        "src/build/a.rs",
        "src/target/b.rs",
        "crates/one/src/vendor/c.rs",
        "src/main/java/com/dist/D.java",
        "tests/build/e.py",
    ] {
        let name = source.rsplit('/').next().unwrap();
        let (name, ext) = name.split_once('.').unwrap();
        let text = match ext {
            "rs" => format!("fn {name}() {{}}\n"),
            "py" => format!("def {name}(): pass\n"),
            _ => format!("package com.dist;\nclass {name} {{}}\n"),
        };
        write(&root, source, &text);
    }
    for made in [
        "build/x.py",
        "target/x.py",
        "web/dist/x.py",
        "src/node_modules/x.py",
        "src/build/__pycache__/x.py",
        "src/tool/target/x.py",
        "src/web/dist/x.py",
    ] {
        write(&root, made, "def made(): pass\n");
    }
    write(&root, "src/tool/Cargo.toml", "[package]\n");
    write(&root, "src/web/package.json", "{}\n");
    assert_eq!(found(&root), ["a", "b", "c", "com.dist.D", "e"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// `axiom watch` asks the fingerprint whether to scan again.
#[test]
fn the_fingerprint_is_of_the_files_a_scan_reads() {
    let root = tmp("fingerprint");
    write(&root, ".gitignore", "out/\n");
    write(&root, "app.py", "def app(): pass\n");
    let index = AstIndex::new();
    let before = index.tree_fingerprint(&root);
    write(&root, "out/copy.py", "def copy(): pass\n");
    assert_eq!(before, index.tree_fingerprint(&root), "nobody reads it");
    write(&root, "lib.py", "def lib(): pass\n");
    assert_ne!(before, index.tree_fingerprint(&root));
    let _ = std::fs::remove_dir_all(&root);
}

/// Zero files from a mistyped path looked like a scan of an empty project.
#[test]
fn a_root_that_is_not_a_directory_is_an_error() {
    let root = tmp("missing");
    write(&root, "app.py", "def app(): pass\n");
    let index = AstIndex::new();
    assert!(index.scan_directory(&root.join("nosuch")).is_err());
    assert!(index.scan_directory(&root.join("app.py")).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

/// A file that is there and cannot be read keeps what is known about it, and
/// the scan says which it was.
#[test]
fn a_file_that_cannot_be_read_is_named_and_not_forgotten() {
    let root = tmp("unread");
    write(&root, "app.py", "def app(): pass\n");
    write(&root, "lib.py", "def lib(): pass\n");
    let index = AstIndex::new();
    let summary = index.scan_directory(&root).expect("scan");
    assert!(summary.unread.is_empty());

    std::fs::write(root.join("lib.py"), [0xff, 0xfe, 0x00, 0xd8]).unwrap();
    let summary = index.scan_directory(&root).expect("scan");
    assert_eq!(summary.files_scanned, 1);
    assert_eq!(summary.unread, ["lib.py"]);
    assert!(index.get_symbol("lib").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

/// Make `at` a link to the directory `to`. On Windows a junction, which unlike a
/// symbolic link takes no privilege to make.
fn link(to: &std::path::Path, at: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).expect("link");
    #[cfg(windows)]
    {
        // To mklink a slash starts an option.
        let plain = |path: &std::path::Path| path.to_string_lossy().replace('/', "\\");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([plain(at), plain(to)])
            .output()
            .expect("run mklink");
        assert!(made.status.success(), "{made:?}");
    }
}

/// A repository can hold a link to anywhere on the machine it is cloned to, and
/// what a scan reads is there for the asking.
#[test]
fn a_link_out_of_the_tree_is_not_followed() {
    let dir = tmp("links");
    let root = dir.join("tree");
    write(&root, "pkg/app.py", "def app(): pass\n");
    write(&dir, "private/secret.py", "def secret(): pass\n");
    link(&dir.join("private"), &root.join("shared"));
    link(&root.join("pkg"), &root.join("alias"));

    let index = AstIndex::new();
    let summary = index.scan_directory(&root).expect("scan");
    assert_eq!(
        index.symbol_paths(),
        ["alias/app.py::app", "pkg/app.py::app"]
    );
    // Said rather than dropped, since somebody may have meant it to be read.
    assert_eq!(summary.unread, ["shared"]);
    let _ = std::fs::remove_dir_all(&dir);
}
