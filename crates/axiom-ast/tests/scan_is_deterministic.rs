//! Scanning is parallel across files, so its result must not depend on the
//! order the workers happen to finish in. Two scans of the same tree produce
//! the same symbols and the same Merkle root.

use axiom_ast::AstIndex;

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "axiom_determinism_{tag}_{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

fn write_tree(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    for i in 0..12 {
        std::fs::write(
            root.join("src").join(format!("mod{i}.rs")),
            format!("pub fn f{i}(x: i32) -> i32 {{\n    helper{i}(x) + 1\n}}\nfn helper{i}(x: i32) -> i32 {{ x }}\n"),
        )
        .unwrap();
    }
    std::fs::write(root.join("app.py"), "def main():\n    return 0\n").unwrap();
    std::fs::write(
        root.join("Gate.java"),
        "public class Gate {\n  void open() {}\n}\n",
    )
    .unwrap();
}

#[test]
fn two_fresh_scans_agree() {
    let root = tmp("root");
    write_tree(&root);

    let a = AstIndex::new();
    a.scan_directory(&root).expect("scan a");
    let b = AstIndex::new();
    b.scan_directory(&root).expect("scan b");

    let mut sa = a.symbol_paths();
    let mut sb = b.symbol_paths();
    sa.sort();
    sb.sort();
    assert_eq!(sa, sb, "the same tree produced different symbol sets");
    assert_eq!(
        a.compute_merkle_root(),
        b.compute_merkle_root(),
        "the same tree produced different Merkle roots"
    );
    assert!(sa.len() >= 25, "expected the whole tree, got {}", sa.len());

    for _ in 0..5 {
        let c = AstIndex::new();
        c.scan_directory(&root).expect("scan c");
        assert_eq!(a.compute_merkle_root(), c.compute_merkle_root());
    }

    let _ = std::fs::remove_dir_all(&root);
}

fn scan(root: &std::path::Path) -> AstIndex {
    let index = AstIndex::new();
    index.scan_directory(root).expect("scan");
    index
}

/// The parser held the types a Java file names in a hash set and listed them as
/// it iterated, and a node's hash covers that list: every Java symbol had a new
/// hash on every scan of a tree nobody had touched.
#[test]
fn an_unchanged_java_file_keeps_its_hashes() {
    let root = tmp("java");
    std::fs::write(
        root.join("Gate.java"),
        "package p;\npublic class Gate {\n    public Order find(Customer c, Invoice i) {\n        return new Store().find(Basket.of(c), Ledger.of(i), Region.EU);\n    }\n}\n",
    )
    .unwrap();
    let first = scan(&root);
    for _ in 0..5 {
        let again = scan(&root);
        for symbol in ["p.Gate", "p.Gate::find"] {
            let node = |index: &AstIndex| {
                let node = index.get_symbol(symbol).expect(symbol);
                (node.hash, node.dependencies)
            };
            assert_eq!(node(&first), node(&again), "{symbol}");
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Modules of one build often declare the same class. Files are parsed at once,
/// and whichever was done last used to be the one the key stood for.
#[test]
fn a_key_many_files_declare_stands_for_all_of_them_every_time() {
    let root = tmp("shared");
    let declare = |module: usize, value: usize| {
        let dir = root.join(format!("m{module}"));
        std::fs::create_dir_all(&dir).unwrap();
        let source = format!(
            "package p;\npublic class GateTest {{\n    @Test\n    public void opens() {{\n        Part{module}.check({value});\n    }}\n}}\n"
        );
        std::fs::write(dir.join("GateTest.java"), source).unwrap();
        std::fs::write(
            dir.join(format!("Part{module}.java")),
            format!("package p;\npublic class Part{module} {{\n}}\n"),
        )
        .unwrap();
    };
    (0..24).for_each(|module| declare(module, 1));

    let first = scan(&root);
    for _ in 0..5 {
        let again = scan(&root);
        assert_eq!(first.compute_merkle_root(), again.compute_merkle_root());
        assert_eq!(
            first.file_of_symbol("p.GateTest"),
            again.file_of_symbol("p.GateTest")
        );
    }

    // Every one of them is a test somebody has to run, and an edit to any of
    // them is an edit to what the key stands for.
    for module in [0, 11, 23] {
        let reached = first
            .compute_blast_radius(&format!("p.Part{module}"), 1)
            .expect("indexed");
        assert!(
            reached
                .impacted_tests
                .iter()
                .any(|t| t == "p.GateTest::opens"),
            "Part{module}: {:?}",
            reached.impacted_tests
        );
        declare(module, 2);
        let hash = |index: &AstIndex| index.get_symbol("p.GateTest::opens").unwrap().hash;
        assert_ne!(hash(&first), hash(&scan(&root)), "m{module} changed");
        declare(module, 1);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// An index is meant to be committed. Written in the order of a hash map, one of
/// an unchanged tree was a new file every time, and its diff was all of it.
#[test]
fn an_unchanged_tree_writes_the_same_file() {
    let root = tmp("file");
    write_tree(&root);
    let saved = |name: &str| {
        let path = root.join(".axiom").join(name);
        scan(&root).save_to_disk(&path).expect("save");
        std::fs::read_to_string(path).expect("read")
    };
    assert!(saved("a.json") == saved("b.json"), "the files differ");
    let _ = std::fs::remove_dir_all(&root);
}

/// The tests came in the order of a hash map, and so did the path that is said
/// to lead to each: the same question had a new answer in every process.
#[test]
fn the_same_question_has_the_same_answer() {
    let root = tmp("radius");
    let mut calls = String::new();
    for i in 0..12 {
        calls.push_str(&format!("def step_{i}():\n    return target()\n\n"));
    }
    std::fs::write(
        root.join("lib.py"),
        format!("def target():\n    return 1\n\n{calls}"),
    )
    .unwrap();
    for i in 0..12 {
        let every: String = (0..12).map(|s| format!("    step_{s}()\n")).collect();
        std::fs::write(
            root.join(format!("test_{i}.py")),
            format!("def test_{i}():\n{every}\ndef test_direct_{i}():\n    target()\n"),
        )
        .unwrap();
    }
    let answer = || {
        let radius = scan(&root)
            .compute_blast_radius("target", 2)
            .expect("target");
        assert_eq!(radius.impacted_tests.len(), 24);
        serde_json::to_value(radius).unwrap()
    };
    let first = answer();
    for _ in 0..5 {
        assert_eq!(first, answer());
    }
    let _ = std::fs::remove_dir_all(&root);
}
