//! Which files of a tree are its source.

use crate::AstIndex;
use ignore::WalkState;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One file a scan reads.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SourceFile {
    /// Its path below the root, with forward slashes: what symbol keys start with.
    pub key: String,
    pub path: PathBuf,
    pub len: u64,
    pub modified: Option<std::time::SystemTime>,
}

/// Every source file under `root`, sorted by key. The one walk there is: a scan,
/// the fingerprint `axiom watch` polls and the check for a stale index have to
/// mean the same files.
///
/// `SKIP_DIRS`, hidden directories and whatever the project's own `.gitignore`
/// and `.ignore` files name are left out, with `.ignore` deciding where the two
/// disagree. They hold when the tree is not a git checkout too, so that a copy
/// of it has the same index. The user's global git excludes are not read: they
/// are not part of the tree, and would make its index depend on the machine.
pub fn source_files(root: &Path) -> std::io::Result<Vec<SourceFile>> {
    // Asked first, because a walk of nothing finds nothing and says so as if it
    // had looked.
    if !std::fs::metadata(root)?.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotADirectory,
            format!("{} is not a directory", root.display()),
        ));
    }

    let walk = ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .parents(true)
        .ignore(true)
        .git_ignore(true)
        .git_exclude(true)
        .require_git(false)
        .follow_links(true)
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            entry.depth() == 0
                || !entry.file_type().is_some_and(|kind| kind.is_dir())
                || !(name.starts_with('.') || AstIndex::SKIP_DIRS.contains(&name.as_ref()))
        })
        .build_parallel();

    let files = Mutex::new(Vec::new());
    let failed = Mutex::new(None);
    walk.run(|| {
        Box::new(|entry| {
            match entry {
                Ok(entry) => files.lock().unwrap().extend(source_file(root, &entry)),
                Err(e) => match e.io_error().map(std::io::Error::kind) {
                    // A link that leads back up or nowhere, or a file that was
                    // gone by the time it was looked at.
                    None | Some(std::io::ErrorKind::NotFound) => {}
                    Some(_) => {
                        *failed.lock().unwrap() = e.into_io_error();
                        return WalkState::Quit;
                    }
                },
            }
            WalkState::Continue
        })
    });
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e);
    }
    let mut files = files.into_inner().unwrap();
    files.sort();
    Ok(files)
}

fn source_file(root: &Path, entry: &ignore::DirEntry) -> Option<SourceFile> {
    let path = entry.path();
    let ext = path.extension()?.to_str()?;
    if !AstIndex::SOURCE_EXTS.contains(&ext) || !entry.file_type()?.is_file() {
        return None;
    }
    let meta = entry.metadata().ok()?;
    Some(SourceFile {
        key: AstIndex::key_under_root(root, path),
        path: path.to_path_buf(),
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}
