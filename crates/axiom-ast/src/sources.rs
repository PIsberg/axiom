//! Which files of a tree are its source.

use crate::AstIndex;
use std::path::{Path, PathBuf};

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
        .build();

    let mut files = Vec::new();
    for entry in walk {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => match e.io_error().map(std::io::Error::kind) {
                // A link that leads back up or nowhere, or a file that was gone
                // by the time it was looked at.
                None | Some(std::io::ErrorKind::NotFound) => continue,
                Some(_) => return Err(e.into_io_error().unwrap_or_else(|| root_error(root))),
            },
        };
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !AstIndex::SOURCE_EXTS.contains(&ext)
            || !entry.file_type().is_some_and(|kind| kind.is_file())
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        files.push(SourceFile {
            key: AstIndex::key_under_root(root, path),
            path: path.to_path_buf(),
            len: meta.len(),
            modified: meta.modified().ok(),
        });
    }
    files.sort();
    Ok(files)
}

fn root_error(root: &Path) -> std::io::Error {
    std::io::Error::other(format!("could not walk {}", root.display()))
}
