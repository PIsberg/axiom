//! Which files of a tree are its source.

use crate::AstIndex;
use crate::drift::{real_path, stays_below_root, without_prefix};
use ignore::WalkState;
use rayon::prelude::*;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// One file a scan reads.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SourceFile {
    /// Its path below the root, with forward slashes: what symbol keys start with.
    pub key: String,
    pub path: PathBuf,
    pub len: u64,
    pub modified: Option<std::time::SystemTime>,
}

/// What a scan finds in a tree.
#[derive(Debug, Clone, Default)]
pub struct Listing {
    /// Sorted by key.
    pub files: Vec<SourceFile>,
    /// The links that lead out of the tree, which are not followed.
    pub links_out: Vec<String>,
}

/// Where the file `key` names is, if that is in the tree at `root`. A key can
/// climb out of it, and so can a link on the way. Both can come with a clone, and
/// what is read here is handed to whoever asks.
pub(crate) fn inside(root: &Path, key: &str) -> Option<PathBuf> {
    let path = root.join(key);
    (stays_below_root(key) && resolves_inside(root, &path)).then_some(path)
}

/// The text that these bytes are, or nothing when they are none: UTF-8, or UTF-16 that says so
/// at its start.
pub fn decoded(bytes: Vec<u8>) -> Option<String> {
    let of_unit: fn([u8; 2]) -> u16 = match bytes.get(..2) {
        Some([0xff, 0xfe]) => u16::from_le_bytes,
        Some([0xfe, 0xff]) => u16::from_be_bytes,
        _ => return String::from_utf8(bytes).ok(),
    };
    let (units, rest) = bytes[2..].as_chunks::<2>();
    let text = char::decode_utf16(units.iter().map(|unit| of_unit(*unit)));
    text.collect::<Result<String, _>>()
        .ok()
        .filter(|_| rest.is_empty())
}

/// The text of a file, or nothing when it cannot be read or has none.
pub(crate) fn text_in(path: &Path) -> Option<String> {
    decoded(std::fs::read(path).ok()?)
}

/// The text of a file that a scan reads. What has no parser is only searched, so there a byte
/// that is no text does no harm to the rest.
pub(crate) fn source_in(path: &Path) -> Option<String> {
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if AstIndex::indexed_extensions().any(|known| known == ext) {
        return text_in(path);
    }
    let bytes = std::fs::read(path).ok()?;
    let lossy = String::from_utf8_lossy(&bytes).into_owned();
    Some(decoded(bytes).unwrap_or(lossy))
}

/// The directory that a file or a directory is in, which for one at the root is `""`.
pub(crate) fn above(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(above, _)| above)
}

/// The text of each file called `name` that is in a directory of these files, or in one
/// above it, by that directory. For what says how a language finds its packages.
pub(crate) fn beside<'a>(
    root: &Path,
    files: impl Iterator<Item = &'a str>,
    name: &str,
) -> Vec<(String, String)> {
    let mut directories: BTreeSet<&str> = BTreeSet::new();
    for file in files {
        let mut directory = above(file);
        while directories.insert(directory) && !directory.is_empty() {
            directory = above(directory);
        }
    }
    let read = |directory: &str| {
        let key = format!("{directory}/{name}");
        let text = std::fs::read_to_string(inside(root, key.trim_start_matches('/'))?).ok()?;
        Some((directory.to_string(), text))
    };
    let mut found: Vec<_> = directories.into_par_iter().filter_map(read).collect();
    found.sort();
    found
}

fn resolves_inside(root: &Path, path: &Path) -> bool {
    // A file that somebody is putting a new one in the place of has no path for a
    // moment. Windows then answers with one outside the tree, so for a file that
    // is no link the question is where its directory is.
    let asked = match path.parent() {
        Some(directory) if !path.is_symlink() => directory,
        _ => path,
    };
    match asked.canonicalize() {
        Ok(real) => without_prefix(real).starts_with(root),
        // It is not there, or it is on a drive that cannot say where it leads,
        // as some RAM disks cannot. No link on the way is enough to know.
        Err(_) => path
            .ancestors()
            .take_while(|part| *part != root)
            .all(|part| !part.is_symlink()),
    }
}

/// The files of the tree at `root` that go by these keys, sorted. For what an
/// indexer other than the parsers here has read, which can be in any language.
pub(crate) fn files_named<'a>(
    root: &Path,
    keys: impl ParallelIterator<Item = &'a String>,
) -> Vec<SourceFile> {
    let mut files: Vec<SourceFile> = keys
        .filter_map(|key| {
            let path = inside(root, key)?;
            let meta = std::fs::metadata(&path).ok()?;
            meta.is_file().then(|| SourceFile {
                key: key.clone(),
                path,
                len: meta.len(),
                modified: meta.modified().ok(),
            })
        })
        .collect();
    files.sort();
    files
}

/// Directories that a tool writes, or that others wrote, and that can be somebody's own
/// module or package as well.
const OUTPUT_DIRS: &[&str] = &["build", "dist", "target", "vendor"];

/// Whether a directory with such a name has source in it: it is in a directory of source,
/// and there is nothing beside it that a tool goes by.
fn is_module(root: &Path, path: &Path) -> bool {
    const MANIFESTS: &[&str] = &[
        "build.gradle",
        "build.gradle.kts",
        "Cargo.toml",
        "CMakeLists.txt",
        "composer.json",
        "go.mod",
        "Makefile",
        "package.json",
        "pom.xml",
        "pyproject.toml",
        "setup.py",
    ];
    let above = path.strip_prefix(root).ok().and_then(Path::parent);
    let mut names = above.into_iter().flatten();
    let is_in_source = names.any(|name| name == "src" || name == "test" || name == "tests");
    is_in_source
        && !MANIFESTS
            .iter()
            .any(|name| path.with_file_name(name).exists())
}

/// Whether a directory is a git worktree beside the main one. What is in it is this same
/// repository again, at another commit, and every name would be there twice.
///
/// `.git` is a file there, as it is in a submodule, which is code of its own. The one says
/// `gitdir: <main>/.git/worktrees/<name>` and the other `gitdir: <main>/.git/modules/<name>`.
fn is_linked_worktree(path: &Path) -> bool {
    let link = path.join(".git");
    if !link.is_file() {
        return false;
    }
    let mut start = String::new();
    let read =
        std::fs::File::open(link).and_then(|file| file.take(4096).read_to_string(&mut start));
    let to = start.strip_prefix("gitdir:").map(|to| Path::new(to.trim()));
    read.is_ok()
        && to
            .and_then(Path::parent)
            .is_some_and(|above| above.file_name().is_some_and(|name| name == "worktrees"))
}

/// Whether the walk goes into a directory with this name and path.
fn is_entered(root: &Path, name: &str, path: &Path) -> bool {
    !(name.starts_with('.')
        || AstIndex::SKIP_DIRS.contains(&name)
        || OUTPUT_DIRS.contains(&name) && !is_module(root, path)
        || is_linked_worktree(path))
}

/// Whether a scan of `root` would come by a file with this key, which may be gone. What a
/// `.gitignore` names is not looked up.
pub(crate) fn is_on_the_way(root: &Path, key: &str) -> bool {
    let mut path = root.to_path_buf();
    let directories = above(key).split('/').filter(|name| !name.is_empty());
    let mut directories = directories.map(|name| {
        path.push(name);
        is_entered(root, name, &path)
    });
    directories.all(|is_entered| is_entered)
}

/// The walk of a tree, before anything is said about its links.
fn walk_of(root: &Path) -> ignore::WalkBuilder {
    let mut walk = ignore::WalkBuilder::new(root);
    walk.standard_filters(false)
        .parents(true)
        .ignore(true)
        .git_ignore(true)
        .git_exclude(true)
        .require_git(false)
        .follow_links(true);
    walk
}

fn is_passed_over(root: &Path, entry: &ignore::DirEntry) -> bool {
    let name = entry.file_name().to_string_lossy();
    entry.file_type().is_some_and(|kind| kind.is_dir()) && !is_entered(root, &name, entry.path())
}

/// Whether a scan of `root` goes into `directory`, which is somewhere below it. Found out by
/// the same walk, along that one way.
pub fn goes_into(root: &Path, directory: &Path) -> bool {
    let (below, to) = (root.to_path_buf(), directory.to_path_buf());
    let mut walk = walk_of(root);
    walk.filter_entry(move |entry| {
        entry.depth() == 0 || to.starts_with(entry.path()) && !is_passed_over(&below, entry)
    });
    walk.build()
        .flatten()
        .any(|entry| entry.path() == directory)
}

/// Every source file under `root`. The one walk there is: a scan,
/// the fingerprint `axiom watch` polls and the check for a stale index have to
/// mean the same files.
///
/// `SKIP_DIRS`, `OUTPUT_DIRS`, hidden directories, linked worktrees and whatever the project's
/// own `.gitignore` and `.ignore` files name are left out, with `.ignore` deciding where the two
/// disagree. They hold when the tree is not a git checkout too, so that a copy
/// of it has the same index. The user's global git excludes are not read: they
/// are not part of the tree, and would make its index depend on the machine.
///
/// A link is followed to somewhere else in the tree and not out of it.
pub fn source_files(root: &Path) -> std::io::Result<Listing> {
    // Asked first, because a walk of nothing finds nothing and says so as if it
    // had looked.
    if !std::fs::metadata(root)?.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotADirectory,
            format!("{} is not a directory", root.display()),
        ));
    }

    let links_out = Arc::new(Mutex::new(Vec::new()));
    let leads_out = {
        let (links_out, root, real_root) = (links_out.clone(), root.to_path_buf(), real_path(root));
        move |entry: &ignore::DirEntry| {
            let out = entry.path_is_symlink() && !resolves_inside(&real_root, entry.path());
            if out && (is_source(entry.path()) || entry.path().is_dir()) {
                let key = AstIndex::key_under_root(&root, entry.path());
                links_out.lock().unwrap().push(key);
            }
            out
        }
    };
    let below = root.to_path_buf();
    let walk = walk_of(root)
        .filter_entry(move |entry| {
            entry.depth() == 0 || !is_passed_over(&below, entry) && !leads_out(entry)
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
    let mut links_out = std::mem::take(&mut *links_out.lock().unwrap());
    links_out.sort();
    Ok(Listing { files, links_out })
}

fn is_source(path: &Path) -> bool {
    let ext = path.extension().and_then(|ext| ext.to_str());
    ext.is_some_and(|ext| AstIndex::SOURCE_EXTS.contains(&ext))
}

fn source_file(root: &Path, entry: &ignore::DirEntry) -> Option<SourceFile> {
    let path = entry.path();
    if !is_source(path) || !entry.file_type()?.is_file() {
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
