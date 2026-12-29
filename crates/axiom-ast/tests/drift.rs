//! An index knows which files it was made from, and which of them have changed.

use axiom_ast::AstIndex;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "axiom-drift-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let tree = Self(dir);
        tree.write("src/app.py", "def app():\n    return 1\n");
        tree.write("src/lib.py", "def lib():\n    return 2\n");
        tree.write("notes.toml", "a = 1\n");
        tree
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn remove(&self, name: &str) {
        std::fs::remove_file(self.0.join(name)).unwrap();
    }

    /// Scan a part of the tree, save the index, and read it back.
    fn indexed(&self, part: &str) -> AstIndex {
        let index = AstIndex::new();
        index.scan_directory(&self.0.join(part)).expect("scan");
        let path = self.0.join(".axiom/index.json");
        index.save_to_disk(&path).expect("save");
        load(&self.0)
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn load(root: &Path) -> AstIndex {
    AstIndex::load_from_disk(&root.join(".axiom/index.json")).expect("load")
}

fn changed(index: &AstIndex) -> Vec<String> {
    let trees = index.drift().expect("an index that knows its files");
    trees.into_iter().flat_map(|tree| tree.changed).collect()
}

#[test]
fn a_file_is_changed_when_its_text_is() {
    let tree = Tree::new();
    let index = tree.indexed("");
    assert!(changed(&index).is_empty());

    // Written again, and with other line endings: git does both.
    tree.write("src/app.py", "def app():\n    return 1\n");
    tree.write("src/lib.py", "def lib():\r\n    return 2\r\n");
    assert!(changed(&index).is_empty());
    tree.write(".gitignore", "out/\n");
    tree.write("out/copy.py", "def copy(): pass\n");
    assert!(changed(&index).is_empty(), "what a scan does not read");

    tree.write("src/app.py", "def app():\n    return 3\n");
    tree.write("new.py", "def new(): pass\n");
    tree.remove("notes.toml");
    assert_eq!(changed(&index), ["new.py", "notes.toml", "src/app.py"]);
    assert_eq!(changed(&index).len(), 3, "and it still is when asked again");

    index.scan_directory(&tree.0).expect("scan");
    assert!(changed(&index).is_empty());
}

/// The hashes are of the text, so a clone is not a changed tree.
#[test]
fn an_index_that_moved_with_its_tree_is_unchanged() {
    let (from, to) = (Tree::new(), Tree::new());
    from.indexed("");
    std::fs::create_dir_all(to.0.join(".axiom")).unwrap();
    std::fs::copy(
        from.0.join(".axiom/index.json"),
        to.0.join(".axiom/index.json"),
    )
    .unwrap();
    let index = load(&to.0);
    assert!(changed(&index).is_empty());
    to.write("src/app.py", "def app(): pass\n");
    assert_eq!(changed(&index), ["src/app.py"]);
    let raw = std::fs::read_to_string(from.0.join(".axiom/index.json")).unwrap();
    let name = from.0.file_name().unwrap().to_string_lossy();
    assert!(!raw.contains(&*name), "the index names this machine");
}

/// Keys of a scanned subtree are relative to it, and a loaded index looked for
/// them under the workspace: no symbol had a file, and no text was found.
#[test]
fn a_subtree_is_still_where_it_was_scanned_after_a_load() {
    let tree = Tree::new();
    let index = tree.indexed("src");
    let file = index.file_of_symbol("app").expect("a file");
    assert!(!file.contains('?'), "not a path to hand to anybody: {file}");
    assert_eq!(
        std::fs::read_to_string(&file).expect("the file is there"),
        "def app():\n    return 1\n"
    );
    assert!(changed(&index).is_empty());
    tree.write("elsewhere.py", "def other(): pass\n");
    tree.write("src/app.py", "def app(): pass\n");
    assert_eq!(changed(&index), ["app.py"]);
}

/// A loaded index and a scan spelled the same root in two ways on Windows, so a
/// file that is still there and no longer source was never dropped.
#[test]
fn a_file_the_project_starts_to_ignore_leaves_a_loaded_index() {
    let tree = Tree::new();
    let index = tree.indexed("");
    tree.write(".gitignore", "src/lib.py\n");
    assert_eq!(changed(&index), ["src/lib.py"]);
    index.scan_directory(&tree.0).expect("scan");
    assert_eq!(index.symbol_paths(), ["src/app.py::app"]);
}

/// A scan under another working directory is no reason to lose track of a tree
/// that is not there: an unmounted disk is not an empty project.
#[test]
fn a_tree_that_is_gone_is_not_an_empty_one() {
    let tree = Tree::new();
    let index = tree.indexed("src");
    std::fs::remove_dir_all(tree.0.join("src")).unwrap();
    let trees = index.drift().expect("known");
    assert_eq!(trees.len(), 1);
    assert!(trees[0].unreadable.is_some(), "{trees:?}");
}

#[test]
fn an_index_from_before_files_were_recorded_says_so() {
    let tree = Tree::new();
    tree.indexed("");
    let path = tree.0.join(".axiom/index.json");
    let mut raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(raw.as_object_mut().unwrap().remove("sources").is_some());
    std::fs::write(&path, raw.to_string()).unwrap();
    assert!(load(&tree.0).drift().is_none());
    // One that holds nothing from a file has nothing to be behind of.
    assert!(AstIndex::new().drift().expect("known").is_empty());
}

/// What an index says about a file depends on who read it. One that another
/// version of axiom saved lacks what that version could not see, and the files
/// being the same is no reason to call it up to date.
#[test]
fn an_index_that_other_parsers_made_is_read_again() {
    let tree = Tree::new();
    assert!(tree.indexed("").drift().expect("known").is_empty());

    let path = tree.0.join(".axiom/index.json");
    let raw = std::fs::read_to_string(&path).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&raw).unwrap();
    // By a version that said which one it was, and by one from before that.
    let mut by_another = saved.clone();
    by_another["sources"]["."]["parsers"] = "another version".into();
    let mut by_an_older = saved;
    let source = by_an_older["sources"]["."].as_object_mut().unwrap();
    assert!(source.remove("parsers").is_some(), "{raw}");

    for mut index in [by_another, by_an_older] {
        // What that version did not see.
        index["nodes"]
            .as_object_mut()
            .unwrap()
            .remove("src/lib.py::lib");
        std::fs::write(&path, index.to_string()).unwrap();
        let index = load(&tree.0);
        assert!(index.get_symbol("lib").is_none());
        let drift = index.drift().expect("known");
        assert_eq!(drift.len(), 1, "{drift:?}");
        assert!(drift[0].other_parsers, "{drift:?}");
        assert!(drift[0].changed.is_empty(), "no file changed: {drift:?}");

        index.rescan(&drift[0]).expect("scan again");
        assert!(index.get_symbol("lib").is_some());
        assert!(index.drift().expect("known").is_empty());
    }
}

/// An index is committed, so it can come from somebody else.
#[test]
fn an_index_does_not_reach_outside_its_tree() {
    let tree = Tree::new();
    tree.write("secret.py", "def secret():\n    return 'NEEDLE'\n");
    tree.write("inner/app.py", "def app(): pass\n");
    tree.write("inner/.axiom/index.json", "");
    let index = AstIndex::new();
    index.scan_directory(&tree.0.join("inner")).expect("scan");
    let path = tree.0.join("inner/.axiom/index.json");
    index.save_to_disk(&path).expect("save");
    let raw = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, raw.replace("app.py", "../secret.py")).unwrap();

    let index = AstIndex::load_from_disk(&path).expect("load");
    assert!(index.symbol_paths().iter().any(|s| s.contains("secret.py")));
    assert_eq!(index.file_of_symbol("app"), None);
    let found = index
        .search("NEEDLE", axiom_ast::SearchMode::Literal, 10)
        .expect("search");
    assert!(found.1.is_empty(), "{found:?}");
}

/// Nor does it say where else on the machine to look.
#[test]
fn a_saved_index_does_not_name_a_tree_outside_its_workspace() {
    let tree = Tree::new();
    tree.write("private/secret.py", "def secret():\n    return 'NEEDLE'\n");
    tree.write("inner/app.py", "def app(): pass\n");
    let index = AstIndex::new();
    index.scan_directory(&tree.0.join("inner")).expect("scan");
    let path = tree.0.join("inner/.axiom/index.json");
    index.save_to_disk(&path).expect("save");
    let raw = std::fs::read_to_string(&path).unwrap();

    let absolute = tree.0.join("private").to_string_lossy().replace('\\', "/");
    for root in [absolute.as_str(), "../private"] {
        let mut named: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let sources = named["sources"].as_object_mut().expect("sources");
        let mut own = sources.remove(".").expect("the tree itself");
        own["files"] = serde_json::json!({ "secret.py": "" });
        sources.insert(root.into(), own);
        named["file_to_symbols"]["secret.py"] = serde_json::json!(["secret.py::secret"]);
        named["nodes"]["secret.py::secret"] = named["nodes"]["app.py::app"].clone();
        named["nodes"]["secret.py::secret"]["symbol_path"] = "secret.py::secret".into();
        std::fs::write(&path, named.to_string()).unwrap();

        let index = AstIndex::load_from_disk(&path).expect("load");
        let found = index
            .search("NEEDLE", axiom_ast::SearchMode::Literal, 10)
            .expect("search");
        assert!(found.1.is_empty(), "{root}: {found:?}");
        assert_eq!(index.file_of_symbol("secret"), None, "{root}");
        let drift = index.drift().expect("known");
        assert_eq!(drift.len(), 1, "{root}: {drift:?}");
        let why = drift[0].unreadable.as_deref().unwrap_or_default();
        assert!(why.contains("outside the workspace"), "{root}: {drift:?}");

        // Nor when the file is gone and the first change writes a new one.
        std::fs::remove_file(&path).unwrap();
        index.persist_symbol(&path, "app.py::app").expect("persist");
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("app.py::app"), "{root}: {saved}");
        assert!(!saved.contains("secret"), "{root}: {saved}");
    }
}

/// Make `at` a link to the directory `to`. On Windows a junction, which unlike a
/// symbolic link takes no privilege to make.
fn link(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).expect("link");
    #[cfg(windows)]
    {
        // To mklink a slash starts an option.
        let plain = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([plain(at), plain(to)])
            .output()
            .expect("run mklink");
        assert!(made.status.success(), "{made:?}");
    }
}

/// Nor does a directory that has become a link since.
#[test]
fn a_saved_index_is_not_followed_through_a_link() {
    let tree = Tree::new();
    tree.write("private/secret.py", "def secret():\n    return 'NEEDLE'\n");
    tree.write("inner/shared/secret.py", "def secret(): pass\n");
    let index = AstIndex::new();
    index.scan_directory(&tree.0.join("inner")).expect("scan");
    let path = tree.0.join("inner/.axiom/index.json");
    index.save_to_disk(&path).expect("save");
    std::fs::remove_dir_all(tree.0.join("inner/shared")).expect("remove");
    link(&tree.0.join("private"), &tree.0.join("inner/shared"));

    let index = AstIndex::load_from_disk(&path).expect("load");
    let found = index
        .search("NEEDLE", axiom_ast::SearchMode::Literal, 10)
        .expect("search");
    assert!(found.1.is_empty(), "{found:?}");
    assert_eq!(index.file_of_symbol("secret"), None);
    assert_eq!(changed(&index), ["shared/secret.py"]);

    // Nor when there is nothing behind it for now.
    std::fs::remove_dir_all(tree.0.join("private")).expect("remove");
    let index = AstIndex::load_from_disk(&path).expect("load");
    assert_eq!(index.file_of_symbol("secret"), None);
}

/// A server that has followed a hundred edits has to say what one started now
/// would.
#[test]
fn a_tree_scanned_again_gives_the_index_a_first_scan_does() {
    let tree = Tree::new();
    let java = |name: &str, body: &str| {
        let text = format!("package p;\npublic class {name} {{\n{body}\n}}\n");
        tree.write(&format!("src/{name}.java"), &text);
    };
    java(
        "Store",
        "    public Order find(int id) { return new Order(); }",
    );
    java("Order", "    public Money price() { return null; }");
    java(
        "Shop extends Store",
        "    @Autowired\n    private Store store;",
    );
    let index = tree.indexed("");

    java(
        "Store",
        "    public Invoice look(int id) { return new Invoice(); }",
    );
    java("Invoice", "    public int total() { return 1; }");
    tree.remove("src/Order.java");
    tree.remove("src/Shop extends Store.java");
    tree.write(
        "src/app.py",
        "def app():\n    return lib()\n\ndef lib(): pass\n",
    );
    for changed in index.drift().expect("known") {
        index.rescan(&changed).expect("rescan");
    }

    let fresh = AstIndex::new();
    fresh.scan_directory(&tree.0).expect("scan");
    let saved = |index: &AstIndex, name: &str| {
        let path = tree.0.join(".axiom").join(name);
        index.save_to_disk(&path).expect("save");
        std::fs::read_to_string(path).expect("read")
    };
    let first = saved(&fresh, "first.json");
    // Both on its own and over what was saved before the edits.
    for name in ["index.json", "again.json"] {
        let again = saved(&index, name);
        for (a, f) in again.lines().zip(first.lines()) {
            assert_eq!(a, f, "{name}");
        }
        assert_eq!(again.len(), first.len(), "{name}");
    }
}

/// Everybody writes a source file by putting a new one in its place. For a
/// moment the old one has no name, and asking the system where it is gets the
/// answer that it is somewhere outside the tree.
#[test]
fn a_file_that_is_being_replaced_is_still_in_its_tree() {
    let tree = Tree::new();
    let index = tree.indexed("");
    let file = tree.0.join("src/app.py");
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            for n in 0..2000 {
                let text = format!("def app():\n    return {n}\n");
                axiom_ast::write_atomically(&file, text.as_bytes()).expect("write");
            }
        });
        let mut asked = 0;
        while !writer.is_finished() {
            assert!(index.file_of_symbol("app").is_some(), "lost after {asked}");
            asked += 1;
        }
    });
}
