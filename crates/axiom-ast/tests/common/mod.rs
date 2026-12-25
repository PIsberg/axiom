//! What the parser tests share: a tree of files, indexed.

use axiom_ast::AstIndex;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A directory of its own, which goes when this does.
pub struct Tree(PathBuf);

impl Tree {
    pub fn of(files: &[(&str, &str)]) -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("axiom-tree-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create the test directory");
        let tree = Self(root);
        for (name, text) in files {
            tree.write(name, text);
        }
        tree
    }

    pub fn write(&self, name: &str, text: &str) {
        let file = self.0.join(name);
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("create its directory");
        std::fs::write(file, text).expect("write the file");
    }

    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn scan(&self) -> AstIndex {
        let index = AstIndex::new();
        index.scan_directory(&self.0).expect("scan the tree");
        index
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The index of a tree with these files.
#[allow(dead_code)]
pub fn indexed(files: &[(&str, &str)]) -> AstIndex {
    Tree::of(files).scan()
}

/// The tests that a change to `symbol` selects at `depth`, sorted.
#[allow(dead_code)]
pub fn selected(index: &AstIndex, symbol: &str, depth: usize) -> Vec<String> {
    let mut tests = index
        .compute_blast_radius(symbol, depth)
        .unwrap_or_else(|| {
            panic!(
                "{symbol} does not name one symbol: {:?}",
                index.symbol_paths()
            )
        })
        .impacted_tests;
    tests.sort();
    tests
}

/// The kind a symbol was indexed as, or nothing when it was not.
#[allow(dead_code)]
pub fn kind(index: &AstIndex, key: &str) -> Option<String> {
    index
        .get_symbol(key)
        .filter(|node| node.symbol_path == key)
        .map(|node| node.kind)
}
