//! Ingesting a SCIP index produces precise nodes and edges.
//!
//! The index here is built in memory rather than by running scip-java, so the
//! test is deterministic and needs no toolchain. It is shaped like a small Java
//! program: a `Gate` class whose `check` calls `isOpen`, and a `GateTest` whose
//! `testOpen` calls `isOpen`. The point is that the edges come from resolved
//! occurrences, so `check` depends on `isOpen` and the blast radius of `isOpen`
//! reaches the test, with no string matching involved.

use axiom_ast::AstIndex;
use axiom_ast::scip_ingest::render_symbol;
use protobuf::EnumOrUnknown;
use protobuf::Message;
use scip::types::symbol_information::Kind;
use scip::types::{Document, Index, Occurrence, Relationship, SymbolInformation};

const DEF: i32 = 1;
const TEST: i32 = 32;

fn sym(name: &str) -> String {
    format!("scip-java maven demo 1.0 {name}")
}

fn occ(symbol: String, line: i32, roles: i32, body_end: i32) -> Occurrence {
    let mut o = Occurrence::new();
    o.symbol = symbol;
    o.range = vec![line, 2, line, 40];
    o.symbol_roles = roles;
    o.enclosing_range = vec![line, 0, body_end, 1];
    o
}

fn info(symbol: String, kind: Kind, display: &str) -> SymbolInformation {
    let mut si = SymbolInformation::new();
    si.symbol = symbol;
    si.kind = EnumOrUnknown::new(kind);
    si.display_name = display.to_string();
    si
}

/// A one-document index used by the file round-trip test below.
fn tiny_index() -> Index {
    let is_open = sym("com/example/Gate#isOpen().");
    let check = sym("com/example/Gate#check().");
    let mut doc = Document::new();
    doc.relative_path = "Gate.java".into();
    doc.occurrences = vec![
        occ(is_open.clone(), 0, DEF, 0),
        occ(check.clone(), 1, DEF, 1),
        occ(is_open.clone(), 1, 8, 1),
    ];
    doc.symbols = vec![
        info(is_open, Kind::Method, "isOpen"),
        info(check, Kind::Method, "check"),
    ];
    let mut index = Index::new();
    index.documents = vec![doc];
    index
}

#[test]
fn a_relationship_becomes_an_edge_even_without_a_reference() {
    // Circle implements Shape. SCIP records that on Circle's SymbolInformation
    // as a relationship, not as a reference occurrence, and it is still an edge:
    // a change to the interface Shape must be able to reach its implementor.
    let shape = sym("com/example/Shape#");
    let circle = sym("com/example/Circle#");

    let mut doc = Document::new();
    doc.relative_path = "Circle.java".into();
    doc.occurrences = vec![
        occ(shape.clone(), 0, DEF, 0),
        occ(circle.clone(), 1, DEF, 1),
    ];

    let mut rel = Relationship::new();
    rel.symbol = shape.clone();
    rel.is_implementation = true;
    let mut circle_info = info(circle.clone(), Kind::Class, "Circle");
    circle_info.relationships = vec![rel];
    doc.symbols = vec![info(shape, Kind::Interface, "Shape"), circle_info];

    let mut index = Index::new();
    index.documents = vec![doc];

    let ast = AstIndex::new();
    ast.ingest_scip_index(&index, &std::env::temp_dir())
        .expect("ingest");

    let circle_node = ast
        .get_symbol("com.example.Circle")
        .expect("Circle indexed");
    assert!(
        circle_node
            .dependencies
            .iter()
            .any(|d| d == "com.example.Shape"),
        "the implementation relationship must be an edge: {:?}",
        circle_node.dependencies
    );

    // So a change to the interface reaches its implementor.
    let radius = ast
        .compute_blast_radius("com.example.Shape", 2)
        .expect("blast radius");
    assert!(
        radius
            .tests_by_depth
            .values()
            .flatten()
            .chain(radius.impacted_tests.iter())
            .count()
            == 0,
        "no tests in this fixture, only the edge matters"
    );
}

#[test]
fn a_scip_file_is_read_from_disk_and_ingested() {
    // The bytes are real SCIP protobuf, so this exercises the same parse the CLI
    // does for a file an indexer wrote, not just the in-memory path.
    let dir = std::env::temp_dir().join(format!(
        "axiom_scipfile_{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let scip_path = dir.join("index.scip");
    std::fs::write(&scip_path, tiny_index().write_to_bytes().unwrap()).unwrap();

    let ast = AstIndex::new();
    let summary = ast.ingest_scip(&scip_path, &dir).expect("ingest the file");
    assert_eq!(summary.nodes_indexed, 2);
    let check = ast
        .get_symbol("com.example.Gate#check")
        .expect("check indexed");
    assert!(
        check
            .dependencies
            .iter()
            .any(|d| d == "com.example.Gate#isOpen"),
        "the edge survived the protobuf round-trip: {:?}",
        check.dependencies
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn render_maps_descriptors_to_a_readable_key() {
    assert_eq!(
        render_symbol("scip-java maven demo 1.0 com/example/Gate#isOpen().").as_deref(),
        Some("com.example.Gate#isOpen")
    );
    assert_eq!(
        render_symbol("scip-java maven demo 1.0 com/example/Gate#").as_deref(),
        Some("com.example.Gate")
    );
    assert_eq!(render_symbol("local 4"), None);
}

#[test]
fn scip_edges_are_resolved_not_matched() {
    let gate = sym("com/example/Gate#");
    let is_open = sym("com/example/Gate#isOpen().");
    let check = sym("com/example/Gate#check().");
    let gate_test = sym("com/example/GateTest#");
    let test_open = sym("com/example/GateTest#testOpen().");

    let mut doc = Document::new();
    doc.relative_path = "src/com/example/Gate.java".into();
    doc.occurrences = vec![
        occ(gate.clone(), 1, DEF, 4),
        occ(is_open.clone(), 2, DEF, 2),
        occ(check.clone(), 3, DEF, 3),
        // check() calls isOpen(): a reference inside check's body.
        occ(is_open.clone(), 3, 8, 3),
        occ(gate_test.clone(), 5, DEF, 7),
        occ(test_open.clone(), 6, DEF | TEST, 6),
        // testOpen() calls isOpen(): a reference inside the test's body.
        occ(is_open.clone(), 6, 8, 6),
    ];
    doc.symbols = vec![
        info(gate, Kind::Class, "Gate"),
        info(is_open.clone(), Kind::Method, "boolean isOpen(int)"),
        info(check.clone(), Kind::Method, "boolean check(int)"),
        info(gate_test, Kind::Class, "GateTest"),
        info(test_open.clone(), Kind::Method, "void testOpen()"),
    ];

    let mut index = Index::new();
    index.documents = vec![doc];

    let ast = AstIndex::new();
    let summary = ast
        .ingest_scip_index(&index, &std::env::temp_dir())
        .expect("ingest");
    assert_eq!(summary.files_scanned, 1);
    assert_eq!(summary.nodes_indexed, 5);

    // The method is indexed under its readable key, carrying its signature.
    let node = ast
        .get_symbol("com.example.Gate#isOpen")
        .expect("isOpen indexed");
    assert_eq!(node.kind, "method");
    assert_eq!(node.signature.as_deref(), Some("boolean isOpen(int)"));

    // The precise edge: check depends on isOpen, resolved from the occurrence,
    // not guessed from the text.
    let check_node = ast
        .get_symbol("com.example.Gate#check")
        .expect("check indexed");
    assert!(
        check_node
            .dependencies
            .iter()
            .any(|d| d == "com.example.Gate#isOpen"),
        "check must depend on isOpen: {:?}",
        check_node.dependencies
    );

    // The test is recognised by the Test role and reaches isOpen, so it is in
    // the blast radius of a change to isOpen.
    let test_node = ast
        .get_symbol("com.example.GateTest#testOpen")
        .expect("test indexed");
    assert_eq!(test_node.kind, "test");

    let radius = ast
        .compute_blast_radius("com.example.Gate#isOpen", 1)
        .expect("blast radius");
    assert!(
        radius
            .impacted_tests
            .iter()
            .any(|t| t == "com.example.GateTest#testOpen"),
        "the test that calls isOpen must be in its blast radius: {:?}",
        radius.impacted_tests
    );
}

#[test]
fn scip_ingest_reads_text_from_disk_when_doc_text_is_omitted() {
    let dir = std::env::temp_dir().join(format!(
        "axiom_scip_disk_{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file_path = dir.join("Gate.java");
    std::fs::write(
        &file_path,
        "public class Gate { boolean isOpen() { return true; } }",
    )
    .unwrap();

    let sym_name = sym("com/example/Gate#isOpen().");
    let mut doc = Document::new();
    doc.relative_path = "Gate.java".to_string();
    doc.text = String::new(); // Omitted in SCIP index
    doc.occurrences = vec![occ(sym_name.clone(), 0, DEF, 0)];
    doc.symbols = vec![info(sym_name, Kind::Method, "boolean isOpen()")];

    let mut index = Index::new();
    index.documents = vec![doc];

    let ast = AstIndex::new();
    let summary = ast.ingest_scip_index(&index, &dir).expect("ingest");
    assert_eq!(summary.files_scanned, 1);

    // Zoekt can search text loaded from disk for SCIP files
    let matches = ast.search_symbols_and_text("isOpen", 10);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].file_path, "Gate.java");

    let _ = std::fs::remove_dir_all(&dir);
}

/// A source write finds the symbol by parsing the file as it reads now, and the
/// line parsers spell a member `Gate::isOpen` where SCIP spells it
/// `Gate#isOpen`. Compared as written the two never met, so no method indexed
/// from SCIP had a `source_text` and none could be written.
#[test]
fn a_member_from_scip_is_located_in_its_file() {
    let source = "package com.example;\n\npublic class Gate {\n    boolean isOpen() {\n        return true;\n    }\n\n    void check() {\n        isOpen();\n    }\n\n    void check(int n) {\n        check();\n    }\n}\n";
    let mut doc = Document::new();
    doc.relative_path = "Gate.java".into();
    doc.text = source.into();
    doc.occurrences = vec![
        occ(sym("com/example/Gate#"), 2, DEF, 14),
        occ(sym("com/example/Gate#isOpen()."), 3, DEF, 5),
        occ(sym("com/example/Gate#check()."), 7, DEF, 9),
        occ(sym("com/example/Gate#check(+1)."), 11, DEF, 13),
    ];
    let mut index = Index::new();
    index.documents = vec![doc];
    let ast = AstIndex::new();
    ast.ingest_scip_index(&index, &std::env::temp_dir())
        .expect("ingest");

    assert_eq!(
        ast.locate_source("com.example.Gate#isOpen", source),
        Ok((3, 6))
    );
    assert_eq!(ast.locate_source("com.example.Gate", source), Ok((2, 15)));

    // Two overloads are one name to the parser, and it says so.
    let refused = ast
        .locate_source("com.example.Gate#check", source)
        .expect_err("two declarations answer to it");
    assert!(refused.contains("declared 2 times"), "{refused}");

    // Another type's member of the same name is not this one.
    let other = source.replace("class Gate", "class Door");
    let refused = ast
        .locate_source("com.example.Gate#isOpen", &other)
        .expect_err("Gate is gone");
    assert!(refused.contains("is not declared"), "{refused}");
}

/// The indexer runs on the project, but the file it wrote is only a file.
#[test]
fn a_document_outside_the_project_is_not_read() {
    let dir = std::env::temp_dir().join(format!("axiom-scip-outside-{}", std::process::id()));
    let project = dir.join("project");
    std::fs::create_dir_all(&project).expect("project");
    std::fs::write(dir.join("Gate.java"), "class Gate { /* NEEDLE */ }\n").expect("write");

    let absolute = dir.join("Gate.java").to_string_lossy().into_owned();
    for path in ["../Gate.java", absolute.as_str()] {
        let mut index = tiny_index();
        index.documents[0].relative_path = path.into();
        let ast = AstIndex::new();
        let summary = ast.ingest_scip_index(&index, &project).expect("ingest");
        let found = ast
            .search("NEEDLE", axiom_ast::SearchMode::Literal, 10)
            .expect("search");
        assert!(found.1.is_empty(), "{path}: {found:?}");
        assert_eq!(summary.unread, [path.replace('\\', "/")], "{path}");
    }
    let _ = std::fs::remove_dir_all(&dir);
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

#[test]
fn a_document_behind_a_link_out_of_the_project_is_not_read() {
    let dir = std::env::temp_dir().join(format!("axiom-scip-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("project")).expect("project");
    std::fs::create_dir_all(dir.join("private")).expect("private");
    std::fs::write(
        dir.join("private/Gate.java"),
        "class Gate { /* NEEDLE */ }\n",
    )
    .expect("write");
    link(&dir.join("private"), &dir.join("project/shared"));

    let mut index = tiny_index();
    index.documents[0].relative_path = "shared/Gate.java".into();
    let ast = AstIndex::new();
    let summary = ast
        .ingest_scip_index(&index, &dir.join("project"))
        .expect("ingest");
    assert_eq!(summary.unread, ["shared/Gate.java"]);
    let found = ast
        .search("NEEDLE", axiom_ast::SearchMode::Literal, 10)
        .expect("search");
    assert!(found.1.is_empty(), "{found:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// SCIP has indexers for languages there is no parser for here.
#[test]
fn a_file_no_parser_reads_changes_only_when_it_does() {
    let dir = std::env::temp_dir().join(format!("axiom-scip-cs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("project");
    let file = dir.join("Gate.cs");
    std::fs::write(&file, "class Gate {}\n").expect("write");
    let mut index = tiny_index();
    index.documents[0].relative_path = "Gate.cs".into();
    let ast = AstIndex::new();
    ast.ingest_scip_index(&index, &dir).expect("ingest");
    let saved = dir.join(".axiom/index.json");
    ast.save_to_disk(&saved).expect("save");

    let loaded = AstIndex::load_from_disk(&saved).expect("load");
    for ast in [&ast, &loaded] {
        let drift = ast.drift().expect("known");
        assert!(drift.is_empty(), "{drift:?}");
    }
    std::fs::write(&file, "class Gate { void Open() {} }\n").expect("edit");
    for ast in [&ast, &loaded] {
        assert_eq!(ast.drift().expect("known")[0].changed, ["Gate.cs"]);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An indexer reads its own language, and a search is about all the text there is.
#[test]
fn what_the_indexer_did_not_read_is_searched() {
    let dir = std::env::temp_dir().join(format!("axiom-scip-search-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("project");
    for name in ["Gate.java", "Other.java", "pom.xml", ".env"] {
        std::fs::write(dir.join(name), "NEEDLE\n").expect("write");
    }
    // The indexer read this one, and the text of it is not UTF-8, so the index has none.
    std::fs::write(dir.join("Gate.java"), b"NEEDLE // \xfc\n").expect("write");
    std::fs::create_dir_all(dir.join(".claude")).expect("directory");
    let ast = AstIndex::new();
    ast.ingest_scip_index(&tiny_index(), &dir).expect("ingest");
    let found = ast
        .search_tree("NEEDLE", axiom_ast::SearchMode::Literal, 10)
        .expect("search");
    let files: Vec<&str> = found.matches.iter().map(|m| m.file_path.as_str()).collect();
    assert_eq!(files, ["Gate.java", "Other.java", "pom.xml"]);
    assert_eq!(found.withheld, [".env"]);
    assert_eq!(found.directories, [".claude"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Where a text is found in an index.
fn places(index: &AstIndex, text: &str) -> Vec<String> {
    let found = index.search_tree(text, axiom_ast::SearchMode::Literal, 10);
    let matches = found.expect("search").matches;
    matches.into_iter().map(|hit| hit.file_path).collect()
}

/// A tree with secrets in it, and names for them that no scan would read. A link to a single
/// file takes a privilege on Windows.
fn tree_with_secrets(name: &str) -> (std::path::PathBuf, Vec<&'static str>) {
    let dir = std::env::temp_dir().join(format!("axiom-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".secrets")).expect("mkdir");
    std::fs::create_dir_all(dir.join(".hidden")).expect("mkdir");
    std::fs::create_dir_all(dir.join("target/generated")).expect("mkdir");
    for (file, text) in [
        (".env", "KEY=NEEDLE\n"),
        (".gitignore", "/local.txt\n/local_settings.py\n/target\n"),
        ("local_settings.py", "NEEDLE = 1\n"),
        ("target/generated/Made.java", "class Made { int MADE; }\n"),
        (".secrets/token.json", "{\"token\": \"NEEDLE\"}\n"),
        (".hidden/Token.java", "class Token { int NEEDLE; }\n"),
        ("local.txt", "NEEDLE\n"),
        (
            "robot.json",
            "{\"key\": \"-----BEGIN PRIVATE KEY-----\\nMIIEvQIBADANBgkqhkiG9w0NEEDLE\"}\n",
        ),
        ("Gate.java", "class Gate { int NEEDLE; }\n"),
        ("Gate.cs", "class Gate { int NEEDLE; }\n"),
    ] {
        std::fs::write(dir.join(file), text).expect("write");
    }
    link(&dir.join(".secrets"), &dir.join("open"));
    let mut names = vec![
        ".env",
        "./.env",
        ".secrets/token.json",
        ".hidden/Token.java",
        "local.txt",
        "local_settings.py",
        "robot.json",
        "open/token.json",
    ];
    if cfg!(windows) {
        // The disk takes each of these for the file without what is behind its name.
        names.extend([".env/.", ".env.", ".env::$DATA", "local.txt.", "LOCAL.TXT"]);
    }
    #[cfg(unix)]
    for (to, at) in [
        (".env", "Settings.java"),
        (".secrets/token.json", "Token.java"),
        ("local.txt", "Local.java"),
    ] {
        link(&dir.join(to), &dir.join(at));
        names.push(at);
    }
    (dir, names)
}

/// The scan passes these over. An index from an indexer names files as well, and it can come
/// with a clone. What it says about such a file is kept, and what is in the file is not read.
#[test]
fn a_document_named_for_a_secret_is_not_read() {
    let (dir, names) = tree_with_secrets("scip-secret");
    // An indexer reads the code that a tool wrote as well.
    let made = "target/generated/Made.java";
    let all = names.iter().copied().chain(["Gate.cs", "Gate.java", made]);
    let mut index = Index::new();
    index.documents = all
        .enumerate()
        .map(|(at, file)| {
            let mut doc = Document::new();
            doc.relative_path = file.into();
            if names.contains(&file) {
                doc.text = "EMBEDDED\n".into();
            }
            let symbol = sym(&format!("com/example/T{at}#"));
            doc.occurrences = vec![occ(symbol.clone(), 0, DEF, 0)];
            doc.symbols = vec![info(symbol, Kind::Class, "")];
            doc
        })
        .collect();
    let ast = AstIndex::new();
    let summary = ast.ingest_scip_index(&index, &dir).expect("ingest");
    let found = places(&ast, "NEEDLE");
    assert_eq!(places(&ast, "EMBEDDED"), [""; 0]);
    assert_eq!(places(&ast, "MADE"), [made]);
    let symbols = ast.list_symbols();
    let reached: Vec<&str> = (0..names.len())
        .filter(|at| {
            let symbol = format!("com.example.T{at}");
            ast.file_of_symbol(&symbol).is_some()
        })
        .map(|at| names[at])
        .collect();
    let of_gate = ast.file_of_symbol(&format!("com.example.T{}", names.len()));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found, ["Gate.cs", "Gate.java"]);
    assert_eq!(summary.unread, names);
    assert_eq!(symbols.len(), names.len() + 3);
    assert!(!format!("{symbols:?}").contains("NEEDLE"), "{symbols:?}");
    assert_eq!(reached, [""; 0]);
    assert!(of_gate.is_some_and(|file| file.ends_with("Gate.cs")));
}

/// A saved index names the files whose text is read again when it is loaded, and the file of a
/// symbol, of which a query gives the text.
#[test]
fn a_saved_index_that_names_a_secret_does_not_get_it() {
    let (dir, mut names) = tree_with_secrets("saved-secret");
    let outside = std::env::temp_dir().join(format!("axiom-outside-{}.txt", std::process::id()));
    std::fs::write(&outside, "NEEDLE\n").expect("write");
    let above = format!("../{}", outside.file_name().unwrap().to_string_lossy());
    let outright = outside.to_string_lossy().replace('\\', "/");
    names.extend([above.as_str(), outright.as_str()]);
    // One that has no text for a parser, and is in the tree.
    std::fs::write(dir.join("Old.java"), b"class Old {} // NEEDLE \xfc\n").expect("write");
    let path = dir.join(".axiom/index.json");
    let index = AstIndex::new();
    index.scan_directory(&dir).expect("scan");
    index.save_to_disk(&path).expect("save");
    let saved = std::fs::read_to_string(&path).expect("read");
    let saved: serde_json::Value = serde_json::from_str(&saved).expect("json");
    assert!(saved["nodes"]["Gate"].is_object(), "{saved}");

    let mut old = saved.clone();
    old.as_object_mut().unwrap().remove("sources");
    let mut of_a_scan = saved.clone();
    let mut of_an_indexer = saved;
    of_an_indexer["sources"]["."]["scip"] = true.into();
    for index in [&mut old, &mut of_a_scan, &mut of_an_indexer] {
        for name in &names {
            let symbol = format!("in {name}");
            index["file_to_symbols"][name] = serde_json::json!([symbol]);
            let mut node = index["nodes"]["Gate"].clone();
            node["symbol_path"] = symbol.clone().into();
            index["nodes"][symbol] = node;
        }
    }
    // Nothing for a hash says that the file has no text that a parser can read.
    let without_text = [&of_a_scan, &of_an_indexer].map(|index| {
        let mut index = index.clone();
        for name in &names {
            index["sources"]["."]["files"][name] = "".into();
        }
        index
    });
    for index in [&mut of_a_scan, &mut of_an_indexer] {
        for name in &names {
            index["sources"]["."]["files"][name] = "0".into();
        }
    }
    let [no_text_scanned, no_text_indexed] = without_text;
    let all = [
        old,
        of_a_scan,
        of_an_indexer,
        no_text_scanned,
        no_text_indexed,
    ];
    let answers = all.map(|named| {
        std::fs::write(&path, named.to_string()).expect("write");
        let index = AstIndex::load_from_disk(&path).expect("load");
        assert!(index.get_symbol("in .env").is_some(), "the fixture");
        assert!(index.file_of_symbol("Gate").is_some(), "the fixture");
        let reached = names.iter().filter(|name| {
            index.file_of_symbol(&format!("in {name}")).is_some() || index.text_of(name).is_some()
        });
        let reached: Vec<String> = reached.map(|name| name.to_string()).collect();
        (places(&index, "NEEDLE"), reached)
    });
    // Whoever looks at the tree finds the one without a parser as well.
    let looked = || vec!["Gate.java", "Gate.cs", "Old.java"];
    let expected = [vec!["Gate.java"], looked(), looked(), looked(), looked()];
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&outside);
    for ((found, reached), expected) in answers.into_iter().zip(expected) {
        assert_eq!(found, expected);
        assert_eq!(reached, [""; 0]);
    }
}

/// Add a line to the `.gitignore` of a tree.
fn write_ignored(dir: &std::path::Path, line: &str) {
    let path = dir.join(".gitignore");
    let known = std::fs::read_to_string(&path).expect("read");
    std::fs::write(path, known + line).expect("write");
}

/// Below a root that the workspace leaves out, every file would look like one of its own.
#[test]
fn a_saved_index_is_not_of_a_tree_that_the_workspace_leaves_out() {
    let (dir, _) = tree_with_secrets("saved-root");
    let path = dir.join(".axiom/index.json");
    let index = AstIndex::new();
    index.scan_directory(&dir).expect("scan");
    index.save_to_disk(&path).expect("save");
    let saved = std::fs::read_to_string(&path).expect("read");
    let saved: serde_json::Value = serde_json::from_str(&saved).expect("json");
    let mut found = Vec::new();
    // As a repository names it, by a link or with a separator that only Windows knows.
    write_ignored(&dir, "/ignored\n");
    let laters = [".later", "ignored", "sub/.later", "sub\\.later"];
    for root in [".secrets", "open", "target/generated"]
        .into_iter()
        .chain(laters)
    {
        for scip in [true, false] {
            let mut named = saved.clone();
            let mut tree = named["sources"]["."].clone();
            tree["scip"] = scip.into();
            tree["files"] = serde_json::json!({"token.json": "0", "Made.java": "0"});
            named["sources"] = serde_json::json!({ root: tree });
            std::fs::write(&path, named.to_string()).expect("write");
            let index = AstIndex::load_from_disk(&path).expect("load");
            // Somebody makes it while the server runs.
            let later = dir.join(root);
            if laters.contains(&root) {
                std::fs::create_dir_all(&later).expect("mkdir");
                std::fs::write(later.join("token.json"), "{\"token\": 1}\n").expect("write");
            }
            let drift = index.drift().expect("known");
            if laters.contains(&root) {
                std::fs::remove_dir_all(&later).expect("remove");
            }
            assert!(drift[0].unreadable.is_some(), "{root}: {drift:?}");
            found.extend(places(&index, "token"));
            found.extend(places(&index, "class Made"));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found, [""; 0]);
}

/// Here an edge leads to the method that is called and not to its type. So what the source says
/// about the type is no reason to leave a test out.
#[test]
fn a_test_is_not_left_out_by_what_the_source_says() {
    let dir = std::env::temp_dir().join(format!("axiom_scip_says_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let files = [
        (
            "Gate.java",
            "package p;\nclass Gate {\n  void open() {}\n}\n",
        ),
        (
            "Hall.java",
            "package p;\nclass Hall {\n  Gate gate() { return new Gate(); }\n}\n",
        ),
        (
            "HallTest.java",
            "package p;\nclass HallTest {\n  @Test void opens() { new Hall().gate().open(); }\n}\n",
        ),
        (
            "GateTest.java",
            "package p;\nclass GateTest {\n  @Test void opens() { new Gate().open(); }\n}\n",
        ),
    ];
    let method = |name: &str| (sym(&format!("p/{name}().")), Kind::Method);
    let class = |name: &str| (sym(&format!("p/{name}#")), Kind::Class);
    let uses: [&[&str]; 4] = [
        &[],
        &["p/Gate#"],
        &["p/Hall#gate().", "p/Gate#open()."],
        &["p/Gate#", "p/Gate#open()."],
    ];
    let names = ["Gate#open", "Hall#gate", "HallTest#opens", "GateTest#opens"];
    let mut index = Index::new();
    for (((name, text), uses), of) in files.iter().zip(uses).zip(names) {
        std::fs::write(dir.join(name), text).expect("write");
        let mut doc = Document::new();
        doc.relative_path = name.to_string();
        let (type_, kind) = class(of.split('#').next().unwrap());
        doc.occurrences.push(occ(type_.clone(), 1, DEF, 3));
        doc.symbols.push(info(type_, kind, name));
        let (one, kind) = method(of);
        let roles = if name.contains("Test") {
            DEF | TEST
        } else {
            DEF
        };
        doc.occurrences.push(occ(one.clone(), 2, roles, 2));
        doc.symbols.push(info(one, kind, of));
        for used in uses {
            doc.occurrences.push(occ(sym(used), 2, 8, 2));
        }
        index.documents.push(doc);
    }
    let ast = AstIndex::new();
    ast.ingest_scip_index(&index, &dir).expect("ingest");
    let both = ["p.GateTest#opens", "p.HallTest#opens"];
    for name in ["p.Gate#open", "p.Gate::open"] {
        let found: Vec<String> = ast.tests_reaching([name]).into_iter().collect();
        assert_eq!(found, both, "{name}: {:?}", ast.symbol_paths());
    }
    std::fs::remove_dir_all(&dir).expect("remove it");
}
