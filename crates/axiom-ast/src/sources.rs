//! Which files of a tree are its source.

use crate::AstIndex;
use crate::drift::{real_path, stays_below_root, without_prefix};
use ignore::WalkState;
use rayon::prelude::*;
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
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
    pub rest: Rest,
}

/// What a tree has beside its source. A search for text goes by it, and nothing else.
#[derive(Debug, Clone, Default)]
pub struct Rest {
    /// The keys of the other files, sorted.
    pub others: Vec<String>,
    /// The source files that a search passes over: a link leads to them, and they are no code.
    pub not_searched: BTreeSet<String>,
    /// The keys of the source files that no parser could read, since their text is not UTF-8.
    pub unread: Vec<String>,
    /// The directories that the walk passes over for what they are called, by name and with how
    /// many there are. What `.gitignore` names is no part of the tree, and not in here.
    pub passed_over: BTreeMap<String, usize>,
    /// The keys of the files that nothing reads, for the secret that their name or the one behind
    /// a link says they hold.
    pub secrets: Vec<String>,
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
    if is_code(path) {
        return text_in(path);
    }
    let bytes = std::fs::read(path).ok()?;
    let lossy = String::from_utf8_lossy(&bytes).into_owned();
    Some(decoded(bytes).unwrap_or(lossy))
}

/// A file with more in it than this is not read for a question.
const LARGEST: u64 = 8 << 20;

/// Why a file that is text is not read.
pub(crate) enum Unread {
    /// It is more than anybody waits for.
    TooLarge,
    Secret,
}

/// The text of a file of any kind. Nothing when it has none, as a picture, or is gone.
pub(crate) fn text_of_any(key: &str, path: &Path) -> Option<Result<String, Unread>> {
    if holds_a_secret(key) {
        return Some(Err(Unread::Secret));
    }
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut bytes = Vec::new();
    // What git goes by as well: there is no zero in a text, but in UTF-16.
    file.by_ref().take(8000).read_to_end(&mut bytes).ok()?;
    let is_utf16 = bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]);
    if bytes.contains(&0) && !is_utf16 {
        return None;
    }
    if len > LARGEST {
        return Some(Err(Unread::TooLarge));
    }
    file.read_to_end(&mut bytes).ok()?;
    let lossy = String::from_utf8_lossy(&bytes).into_owned();
    let text = decoded(bytes).unwrap_or(lossy);
    if !is_code(path) && has_a_secret_in_it(path, &text) {
        return Some(Err(Unread::Secret));
    }
    Some(Ok(text))
}

/// Whether a text has a private key in it, whatever its file is called, or a file of cargo a
/// token.
pub(crate) fn has_a_secret_in_it(path: &Path, text: &str) -> bool {
    let is_of_cargo = path.parent().is_some_and(|above| above.ends_with(".cargo"));
    has_a_key_in_it(text) || is_of_cargo && text.lines().any(gives_a_token)
}

/// A key can come after its certificate, and JSON has it in one line with `\n` for each end of
/// one. Text about keys has the mark and nothing of a key behind it.
///
/// Where something stands in front of the mark, as in YAML, TOML and a patch, the key starts on
/// the next line, and one that is locked has headers before it. It is told by a line of it then.
fn has_a_key_in_it(text: &str) -> bool {
    const ENDS: [&str; 2] = ["PRIVATE KEY-----", "PRIVATE KEY BLOCK-----"];
    text.match_indices("-----BEGIN ").any(|(at, mark)| {
        // No more than it takes: a line can be the whole file, with a mark in every part of it.
        let rest = &text[at + mark.len()..];
        let line = rest.chars().take_while(|c| *c != '\n');
        let line: String = line.take(100).collect();
        let ends = ENDS
            .iter()
            .filter_map(|end| Some(line.find(end)? + end.len()));
        let Some(end) = ends.min() else {
            return false;
        };
        let before = text[..at].trim_end_matches(['\u{feff}', ' ', '\t']);
        let is_alone =
            (before.is_empty() || before.ends_with('\n')) && line[end..].trim().is_empty();
        let is_of_a_key = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
        let behind = line[end..].trim_start_matches(['\\', 'n', 'r', ' ']);
        if is_alone || behind.chars().take_while(is_of_a_key).count() >= 16 {
            return true;
        }
        // Up to the next mark, which keeps this from reading a file once for each of them.
        let key = rest[end..].split("-----").next().unwrap_or_default();
        let key: String = key.chars().take(1000).collect();
        key.split(|c| !is_of_a_key(&c)).any(is_a_line_of_a_key)
    })
}

/// Whether this is as long as a line of a key and as mixed. A hash has no capitals, and a path
/// has hardly ever a digit in it.
fn is_a_line_of_a_key(word: &str) -> bool {
    let has = |kind: fn(&u8) -> bool| word.as_bytes().iter().any(kind);
    word.len() >= 40
        && has(u8::is_ascii_uppercase)
        && has(u8::is_ascii_lowercase)
        && has(u8::is_ascii_digit)
}

/// Whether a line of TOML gives a token, also within a table: `own = { "token" = "..." }`.
fn gives_a_token(line: &str) -> bool {
    let mut parts: Vec<&str> = line.split('=').collect();
    parts.pop();
    parts.iter().any(|name| {
        let name = name.trim_end().trim_end_matches(['"', '\'']).to_lowercase();
        name.ends_with("token") || name.ends_with("secret-key")
    })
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

/// Whether a path below `root` says itself where it is, with no link on the way.
fn has_no_link(root: &Path, path: &Path) -> bool {
    path.ancestors()
        .take_while(|part| *part != root)
        .all(|part| !part.is_symlink())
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
        Err(_) => has_no_link(root, path),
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

/// Hidden directories with text in them that people write and look for. What is in one is
/// searched and not indexed.
const SEARCHED_DIRS: &[&str] = &[".github", ".gitlab", ".circleci", ".cargo", ".mvn"];

fn is_only_searched(key: &str) -> bool {
    above(key)
        .split('/')
        .any(|directory| SEARCHED_DIRS.contains(&directory))
}

/// Whether a file is there to hold a secret. An agent that may not open it may search the tree.
pub(crate) fn holds_a_secret(key: &str) -> bool {
    const NAMES: &[&str] = &[
        "_netrc",
        ".dockercfg",
        ".envrc",
        ".git-credentials",
        ".htpasswd",
        ".my.cnf",
        ".netrc",
        ".npmrc",
        ".pgpass",
        ".pypirc",
        ".s3cfg",
        ".terraformrc",
        ".vault-token",
        ".yarnrc",
        ".yarnrc.yml",
        "credentials",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "id_rsa",
        "kubeconfig",
    ];
    // In each format that a program is given its settings in.
    const STEMS: &[&str] = &["credentials", "secret", "secrets"];
    const FORMATS: &[&str] = &["json", "toml", "yaml", "yml"];
    const KINDS: &[&str] = &[".env", ".kdbx", ".key", ".p8", ".pem", ".ppk"];
    // With something behind it as well, as in `terraform.tfstate.backup`.
    const PARTS: &[&str] = &[".tfstate", ".tfvars"];
    const SHOWS_HOW: &[&str] = &[".example", ".sample", ".template"];
    let key = key.to_lowercase();
    let name = key.rsplit('/').next().unwrap_or(&key);
    let ends_in = |ends: &[&str]| ends.iter().any(|end| name.ends_with(end));
    // `secrets.prod.yaml` is one, and `secrets.example.yaml` shows how one is written.
    let is_of_settings = name.split('.').next().is_some_and(|it| STEMS.contains(&it))
        && name
            .rsplit('.')
            .next()
            .is_some_and(|it| FORMATS.contains(&it))
        && !SHOWS_HOW.iter().any(|how| name.contains(how));
    let is_of_a_family = name.starts_with(".env") || PARTS.iter().any(|part| name.contains(part));
    NAMES.contains(&name)
        || is_of_settings
        || ends_in(KINDS)
        || is_of_a_family && !ends_in(SHOWS_HOW)
        || key.ends_with(".mvn/settings.xml")
}

/// The path and the key that a file below `root` has without a link on the way, and as the disk
/// spells them: `.env.` and `.env/.` are `.env` on Windows. Nothing when that
/// cannot be told.
fn as_it_is(root: &Path, path: &Path) -> Option<(PathBuf, String)> {
    let real = match path.canonicalize().map(without_prefix) {
        Ok(real) if real.starts_with(root) => real,
        _ if path.is_symlink() => return None,
        // Somebody is replacing it, or the drive cannot say: see `resolves_inside`.
        _ => {
            let directory = path.parent()?;
            let real = directory.canonicalize().map(without_prefix).ok();
            let as_said = || has_no_link(root, directory).then(|| directory.to_path_buf());
            real.or_else(as_said)?.join(path.file_name()?)
        }
    };
    let key = AstIndex::key_under_root(root, &real);
    Some((real, key))
}

/// Whether a file is there for a secret, by what it really is. A name that leads to it says
/// nothing of that: `settings.py` can be `.env`, and its lines were symbols then. A file that
/// nobody reads by its own name, as `.secrets/token`, is taken for one, and `is_read` is asked
/// for that. Code can have a key in it and is read.
fn is_a_secret(real: &Path, key: &str, is_read: impl Fn(&str) -> bool) -> bool {
    holds_a_secret(key)
        || !is_code(real)
            && (!is_read(key)
                || source_in(real).is_none_or(|text| has_a_secret_in_it(Path::new(key), &text)))
}

/// Whether the file `key` at `path` may be read because an index or an indexer names it. Either
/// can come with a clone, so what a scan passes over is none, but for code in a directory that a
/// tool writes, which an indexer reads. `is_read` says whether the walk comes by a file.
pub(crate) fn may_be_read(
    root: &Path,
    key: &str,
    path: &Path,
    is_read: impl Fn(&str) -> bool,
) -> bool {
    if path.symlink_metadata().is_err() {
        // There is nothing to read, or not yet.
        return !holds_a_secret(key);
    }
    let Some((real, real_key)) = as_it_is(root, path) else {
        return false;
    };
    let mut directories = above(&real_key).split('/');
    let is_hidden = directories.clone().any(|name| name.starts_with('.'));
    let is_made =
        is_code(&real) && !is_hidden && directories.any(|name| OUTPUT_DIRS.contains(&name));
    // The walk follows a link into a directory that it leaves out, and code is read there.
    let is_walked = || is_read(&real_key) || real_key != key && is_read(key);
    !holds_a_secret(key) && (is_made || is_walked()) && !is_a_secret(&real, &real_key, &is_read)
}

/// The keys of all that the walk of a tree comes by.
pub(crate) fn walked(root: &Path) -> HashSet<String> {
    let listing = source_files(root).unwrap_or_default();
    let files = listing.files.into_iter().map(|file| file.key);
    files.chain(listing.rest.others).collect()
}

/// Whether the walk goes into a directory with this name and path, unless it is a linked
/// worktree.
fn is_entered(root: &Path, name: &str, path: &Path) -> bool {
    !(name.starts_with('.')
        || AstIndex::SKIP_DIRS.contains(&name)
        || OUTPUT_DIRS.contains(&name) && !is_module(root, path))
}

/// Where the repository at `root` says that its linked worktrees are. Nothing is looked up:
/// what is in there can name any path.
fn said_worktrees(root: &Path) -> HashSet<PathBuf> {
    let kept = std::fs::read_dir(root.join(".git/worktrees"));
    let links = kept.into_iter().flatten().flatten().filter_map(|kept| {
        let link = std::fs::read_to_string(kept.path().join("gitdir")).ok()?;
        Some(Path::new(link.trim()).parent()?.to_path_buf())
    });
    links.collect()
}

/// Whether a scan of `root` would come by a file with this key, which may be gone. What a
/// `.gitignore` names is not looked up.
pub(crate) fn is_on_the_way(root: &Path, key: &str) -> bool {
    let mut path = root.to_path_buf();
    let directories = above(key).split('/').filter(|name| !name.is_empty());
    let mut directories = directories.map(|name| {
        path.push(name);
        is_entered(root, name, &path) && !is_linked_worktree(&path)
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

/// Whether a scan of `root` goes into `directory`, which is somewhere below it.
pub fn goes_into(root: &Path, directory: &Path) -> bool {
    gets_to(root, directory, &[])
}

/// Whether the walk of a tree comes by the file `key`.
pub(crate) fn comes_by(root: &Path, key: &str) -> bool {
    gets_to(root, &root.join(key), SEARCHED_DIRS)
}

/// Whether the walk gets to `to`, found out by the same walk along that one way. It goes into
/// the directories called as in `also` as well.
fn gets_to(root: &Path, to: &Path, also: &'static [&str]) -> bool {
    let (below, on_the_way) = (root.to_path_buf(), to.to_path_buf());
    let mut walk = walk_of(root);
    walk.filter_entry(move |entry| {
        let is_searched = also.contains(&entry.file_name().to_string_lossy().as_ref());
        entry.depth() == 0
            || on_the_way.starts_with(entry.path())
                && (is_searched || !is_passed_over(&below, entry))
                && !is_linked_worktree(entry.path())
    });
    walk.build().flatten().any(|entry| entry.path() == to)
}

/// Every source file under `root`, and the names of the others. The one walk there is: a scan,
/// the fingerprint `axiom watch` polls and the check for a stale index have to
/// mean the same files.
///
/// `SKIP_DIRS`, `OUTPUT_DIRS`, hidden directories, linked worktrees and whatever the project's
/// own `.gitignore` and `.ignore` files name are left out, with `.ignore` deciding where the two
/// disagree. They hold when the tree is not a git checkout too, so that a copy
/// of it has the same index. The user's global git excludes are not read: they
/// are not part of the tree, and would make its index depend on the machine.
///
/// A link is followed to somewhere else in the tree and not out of it, nor to a file that is
/// there for a secret.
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
    let links_in = Arc::new(Mutex::new(Vec::new()));
    let leads_out = {
        let (links_out, links_in) = (links_out.clone(), links_in.clone());
        let (root, real_root) = (root.to_path_buf(), real_path(root));
        move |entry: &ignore::DirEntry| {
            if !entry.path_is_symlink() {
                return false;
            }
            let key = AstIndex::key_under_root(&root, entry.path());
            let out = !resolves_inside(&real_root, entry.path());
            if !out {
                links_in.lock().unwrap().push(key);
            } else if is_source(entry.path()) || entry.path().is_dir() {
                links_out.lock().unwrap().push(key);
            }
            out
        }
    };
    let below = root.to_path_buf();
    // To ask each directory whether it is one took more time than all the rest: 140 ms of
    // 400 for each request, in a tree with 5,500 directories.
    let worktrees = said_worktrees(root);
    let passed_over = Arc::new(Mutex::new(BTreeMap::new()));
    let passes = passed_over.clone();
    let walk = walk_of(root)
        .filter_entry(move |entry| {
            if entry.depth() == 0 {
                return true;
            }
            let name = entry.file_name().to_string_lossy();
            if !SEARCHED_DIRS.contains(&name.as_ref()) && is_passed_over(&below, entry) {
                // What git and axiom keep is not the project's.
                if name != ".git" && name != ".axiom" {
                    *passes.lock().unwrap().entry(name.into_owned()).or_default() += 1;
                }
                return false;
            }
            !(worktrees.contains(entry.path()) && is_linked_worktree(entry.path()))
                && !leads_out(entry)
        })
        .build_parallel();

    let files = Mutex::new(Vec::new());
    let others = Mutex::new(Vec::new());
    let secrets = Mutex::new(Vec::new());
    let failed = Mutex::new(None);
    walk.run(|| {
        Box::new(|entry| {
            match entry {
                Ok(entry) if entry.file_type().is_none_or(|kind| !kind.is_file()) => {}
                Ok(entry) => {
                    let key = AstIndex::key_under_root(root, entry.path());
                    if is_source(entry.path()) && !is_only_searched(&key) {
                        files.lock().unwrap().extend(source_file(key, &entry));
                    } else {
                        let is_secret = holds_a_secret(&key);
                        let to = if is_secret { &secrets } else { &others };
                        to.lock().unwrap().push(key);
                    }
                }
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
    let mut others: Vec<String> = others.into_inner().unwrap();
    // A worktree that the repository did not name shows by its `.git`, which is a file.
    let worktrees: BTreeSet<String> = others
        .iter()
        .filter_map(|key| key.strip_suffix("/.git"))
        .filter(|directory| is_linked_worktree(&root.join(directory)))
        .map(str::to_string)
        .collect();
    let mut links_out = std::mem::take(&mut *links_out.lock().unwrap());
    links_out.retain(|key| !is_at_or_below(key, &worktrees));
    links_out.sort();
    let links_in: BTreeSet<String> = links_in.lock().unwrap().drain(..).collect();
    let is_behind_a_link = |key: &str| is_at_or_below(key, &links_in);
    let mut files: Vec<SourceFile> = files.into_inner().unwrap();
    files.retain(|file| !is_at_or_below(&file.key, &worktrees));
    others.retain(|key| !is_at_or_below(key, &worktrees));
    let mut secrets: Vec<String> = secrets.into_inner().unwrap();
    secrets.retain(|key| !is_at_or_below(key, &worktrees) && !is_behind_a_link(key));
    let renamed: HashSet<String> = {
        let real_root = real_path(root);
        // In a directory that is a link a file has its own name still.
        let is_renamed = |file: &&SourceFile| is_code(&file.path) && links_in.contains(&file.key);
        let all = LazyCell::new(|| {
            let keys = files.iter().map(|file| &file.key).chain(&others);
            keys.map(String::as_str).collect::<HashSet<&str>>()
        });
        let is_secret = |file: &&SourceFile| {
            as_it_is(&real_root, &file.path)
                .is_none_or(|(real, key)| is_a_secret(&real, &key, |key| all.contains(key)))
        };
        let renamed = files.iter().filter(is_renamed).filter(is_secret);
        renamed.map(|file| file.key.clone()).collect()
    };
    files.retain(|file| !renamed.contains(&file.key));
    files.sort();
    secrets.extend(renamed);
    secrets.sort();
    // Under its own name it is there as well, unless that is one that is not searched.
    others.retain(|key| !is_behind_a_link(key));
    others.sort();
    let not_searched = files
        .iter()
        .filter(|file| !is_code(&file.path) && is_behind_a_link(&file.key))
        .map(|file| file.key.clone())
        .collect();
    let passed_over = std::mem::take(&mut *passed_over.lock().unwrap());
    Ok(Listing {
        files,
        links_out,
        rest: Rest {
            others,
            not_searched,
            // It takes an index to know which.
            unread: Vec::new(),
            passed_over,
            secrets,
        },
    })
}

/// Whether a path is one of these, or in one of them.
fn is_at_or_below(path: &str, directories: &BTreeSet<String>) -> bool {
    let mut ways = std::iter::successors(Some(path), |at| {
        Some(above(at)).filter(|above| !above.is_empty())
    });
    !directories.is_empty() && ways.any(|at| directories.contains(at))
}

/// Whether there is a parser for a file.
pub(crate) fn is_code(path: &Path) -> bool {
    let ext = path.extension().and_then(|ext| ext.to_str());
    ext.is_some_and(|ext| AstIndex::indexed_extensions().any(|known| known == ext))
}

pub(crate) fn is_source(path: &Path) -> bool {
    let ext = path.extension().and_then(|ext| ext.to_str());
    ext.is_some_and(|ext| AstIndex::SOURCE_EXTS.contains(&ext))
}

fn source_file(key: String, entry: &ignore::DirEntry) -> Option<SourceFile> {
    let meta = entry.metadata().ok()?;
    Some(SourceFile {
        key,
        path: entry.path().to_path_buf(),
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}
