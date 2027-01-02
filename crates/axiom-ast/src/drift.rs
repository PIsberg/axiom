//! What an index was made from, and whether that is still there.
//!
//! An index is asked about code that people and agents are changing. It keeps a
//! hash of every file it read, so that it can say which have changed since, and
//! a scan of those trees is what brings it up to date.

use crate::sources::{Listing, Rest, SourceFile, files_named, goes_into, source_files, source_in};
use crate::{AstIndex, write_in_key_order};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// The files of one tree, as they were when it was indexed.
#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Source {
    /// Whether a language's own indexer read the tree. A scan would replace
    /// what that resolved with what the line parsers can.
    #[serde(default)]
    pub scip: bool,
    /// Which version of the parsers read the tree. Empty for an index from
    /// before that was recorded, and for one an indexer made.
    #[serde(default)]
    pub parsers: String,
    /// The hash of each file's text by its key, or nothing for a file that was
    /// not readable as text.
    #[serde(serialize_with = "write_in_key_order")]
    pub files: HashMap<String, String>,
    /// How the files looked in their directories when the hashes were last
    /// compared, which is what makes asking again cheap.
    #[serde(skip)]
    pub seen: Vec<SourceFile>,
    /// What else there was in the tree at the last look, which is searched and not indexed.
    #[serde(skip)]
    pub rest: Rest,
    /// Whether a saved index named a tree outside the workspace it is in.
    #[serde(skip)]
    pub outside: bool,
}

/// The trees an index was made from: by absolute root in memory, and by root
/// relative to the workspace on disk. `None` for an index that was written
/// before this was recorded.
pub(crate) type Sources<Root> = Option<BTreeMap<Root, Source>>;

/// The version of the parsers in this build, from `build.rs`.
pub(crate) const PARSERS: &str = env!("AXIOM_PARSERS");

/// A tree that is not as it was when it was indexed.
#[derive(Debug, Clone)]
pub struct Drift {
    pub root: PathBuf,
    /// The keys of the files that were changed, added or removed.
    pub changed: Vec<String>,
    /// Why the tree could not be looked at, when it could not.
    pub unreadable: Option<String>,
    /// Whether an indexer read the tree, so that scanning it is not a way to
    /// bring it up to date.
    pub scip: bool,
    /// Whether another version of the parsers read it, so that the index can lack
    /// symbols and edges of files that have not changed.
    pub other_parsers: bool,
}

/// How a file looked when an index was read from it or written to it.
pub(crate) type Stamp = Option<(u64, Option<std::time::SystemTime>)>;

pub(crate) fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

/// The hash a file's text is known by. Line endings are left out of it, since
/// git writes the same file with either.
pub(crate) fn digest(text: Option<&str>) -> String {
    let Some(text) = text else {
        return String::new();
    };
    if text.contains('\r') {
        return digest(Some(&text.replace("\r\n", "\n")));
    }
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

/// How a root is written into an index: relative to the workspace, so that the
/// two can move together, unless it is somewhere else altogether.
pub(crate) fn portable_root(root: &Path, workspace: &Path) -> String {
    let relative = match root.strip_prefix(workspace) {
        Ok(inside) if inside.as_os_str().is_empty() => ".".to_string(),
        Ok(inside) => inside.to_string_lossy().into_owned(),
        Err(_) => root.to_string_lossy().into_owned(),
    };
    relative.replace('\\', "/")
}

/// The path a stored root stands for, if that is in the workspace. An index can
/// come with a clone, and one that names another directory is not a reason to
/// read what is there. Nor is one that names a directory which a scan of the workspace
/// leaves out: below `.secrets` every file would look like one of its own.
pub(crate) fn root_in(workspace: &Path, stored: &str) -> Option<PathBuf> {
    let root = stays_below_root(stored).then(|| real_path(&workspace.join(stored)))?;
    // One that is not there is none. Somebody could make it, or a link in its place, while a
    // server runs.
    let is_a_part = || root.starts_with(workspace) && goes_into(workspace, &root);
    (root == workspace || is_a_part()).then_some(root)
}

/// The one spelling of a directory that roots are compared and joined in. On
/// Windows that is without the `\\?\` that resolving it adds, since agents are
/// given these paths to open.
pub fn real_path(path: &Path) -> PathBuf {
    path.canonicalize()
        .map_or_else(|_| path.to_path_buf(), without_prefix)
}

pub(crate) fn without_prefix(real: PathBuf) -> PathBuf {
    match real.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(plain) if plain.as_bytes().get(1) == Some(&b':') => PathBuf::from(plain),
        _ => real,
    }
}

/// Whether a path from an index stays below the directory it is relative to.
pub(crate) fn stays_below_root(key: &str) -> bool {
    use std::path::Component;
    Path::new(key)
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

impl AstIndex {
    /// The trees that have changed since they were indexed. `None` when the
    /// index does not say what it was made from.
    ///
    /// One look into each directory when nothing has changed. A file that looks
    /// different is read, and counts when its text is. A tree that another
    /// version of the parsers read has changed too, whatever its files say.
    pub fn drift(&self) -> Option<Vec<Drift>> {
        let mut sources = self.sources.write().unwrap();
        let drift = sources
            .as_mut()?
            .iter_mut()
            .filter_map(|(root, source)| {
                let other_parsers = !source.scip && source.parsers != PARSERS;
                let (changed, unreadable) = match source.compare(root) {
                    Ok(changed) if changed.is_empty() && !other_parsers => return None,
                    Ok(changed) => (changed, None),
                    Err(e) => (Vec::new(), Some(e.to_string())),
                };
                Some(Drift {
                    root: root.clone(),
                    changed,
                    unreadable,
                    scip: source.scip,
                    other_parsers,
                })
            })
            .collect();
        Some(drift)
    }

    /// Scan a tree that has changed, and keep what was recorded about a symbol
    /// without writing its file for as long as that file has not changed.
    pub fn rescan(&self, drift: &Drift) -> std::io::Result<()> {
        let changed: HashSet<&String> = drift.changed.iter().collect();
        let recorded: Vec<_> = {
            let nodes = self.nodes.read().unwrap();
            let file_of = self.symbol_to_file.read().unwrap();
            let recorded = self.recorded.read().unwrap();
            recorded
                .iter()
                .filter(|symbol| file_of.get(*symbol).is_none_or(|f| !changed.contains(f)))
                .filter_map(|symbol| Some((symbol.clone(), nodes.get(symbol)?.clone())))
                .collect()
        };
        self.scan_directory(&drift.root)?;
        for (symbol, node) in recorded {
            self.restore_symbol(&symbol, Some(node));
            self.recorded.write().unwrap().insert(symbol);
        }
        Ok(())
    }

    /// Whether the index file at `path` is another one than this was read from
    /// or last written to.
    pub fn is_behind(&self, path: &Path) -> bool {
        let now = stamp(path);
        now.is_some() && now != *self.saved_as.read().unwrap()
    }

    /// Read the index at `path` in place of this one. What is here and came from
    /// no file stays: nobody can have found it to be gone.
    pub fn reload(&self, path: &Path) -> std::io::Result<()> {
        let fresh = Self::load_from_disk(path)?;
        let from_no_file: Vec<_> = {
            let file_of = self.symbol_to_file.read().unwrap();
            let nodes = self.nodes.read().unwrap();
            let all = nodes.iter();
            all.filter(|(symbol, _)| !file_of.contains_key(*symbol))
                .map(|(symbol, node)| (symbol.clone(), node.clone()))
                .collect()
        };
        if !from_no_file.is_empty() {
            let mut nodes = fresh.nodes.write().unwrap();
            for (symbol, node) in from_no_file {
                nodes.entry(symbol).or_insert(node);
            }
            drop(nodes);
            fresh.rebuild_reverse_deps();
        }
        self.replace_with(fresh);
        Ok(())
    }

    /// Become the index of the tree at `root`, with nothing left of what this one held.
    pub fn read_anew(&self, root: &Path) -> std::io::Result<()> {
        let fresh = Self::new();
        fresh.scan_directory(root)?;
        // The file is the one that was read, and no news.
        *fresh.saved_as.write().unwrap() = *self.saved_as.read().unwrap();
        self.replace_with(fresh);
        Ok(())
    }

    /// Take the index at `path` as known without reading it, so that only what
    /// is written there from now on is news.
    pub fn disregard(&self, path: &Path) {
        *self.saved_as.write().unwrap() = stamp(path);
    }

    /// Become `other`, in place, for those who hold this one.
    fn replace_with(&self, other: AstIndex) {
        fn set<T>(to: &RwLock<T>, from: RwLock<T>) {
            *to.write().unwrap() = from.into_inner().unwrap();
        }
        // Taken apart by name, so that a field added later is not left behind.
        let AstIndex {
            nodes,
            reverse_deps,
            cas_cache,
            zoekt_index,
            file_to_symbols,
            type_hierarchy,
            interface_implementors,
            di_consumers,
            di_providers,
            forgotten_symbols,
            forgotten_files,
            scan_root,
            file_roots,
            symbol_to_file,
            symbol_lines,
            pending_refs,
            extents,
            jvm_files,
            modules,
            go_files,
            rust_files,
            sources,
            recorded,
            saved_as,
            loads,
            // What is in there goes by the texts of the files, so that of this one is as good.
            jvm_said: _,
            services,
        } = other;
        set(&self.nodes, nodes);
        set(&self.reverse_deps, reverse_deps);
        set(&self.cas_cache, cas_cache);
        set(&self.zoekt_index, zoekt_index);
        set(&self.jvm_files, jvm_files);
        set(&self.modules, modules);
        set(&self.go_files, go_files);
        set(&self.rust_files, rust_files);
        set(&self.file_to_symbols, file_to_symbols);
        set(&self.type_hierarchy, type_hierarchy);
        set(&self.interface_implementors, interface_implementors);
        set(&self.di_consumers, di_consumers);
        set(&self.di_providers, di_providers);
        set(&self.forgotten_symbols, forgotten_symbols);
        set(&self.forgotten_files, forgotten_files);
        set(&self.scan_root, scan_root);
        set(&self.file_roots, file_roots);
        set(&self.symbol_to_file, symbol_to_file);
        set(&self.symbol_lines, symbol_lines);
        set(&self.pending_refs, pending_refs);
        set(&self.extents, extents);
        set(&self.sources, sources);
        set(&self.recorded, recorded);
        set(&self.saved_as, saved_as);
        set(&self.loads, loads);
        set(&self.services, services);
    }
}

impl Source {
    /// Keep what a look at the tree found: these source files, and the rest. Which of them have
    /// no text is asked of those that the walk came by, and not of the index. That can come with
    /// a clone, and one that names a file is no reason to read it.
    pub fn keep(&mut self, listed: &[SourceFile], rest: Rest) {
        self.rest = rest;
        // An indexer's files are looked up by the names that the index has.
        if self.scip {
            return;
        }
        let has_no_text = |key: &&String| self.files.get(*key).is_some_and(|it| it.is_empty());
        let is_searched = |key: &&String| !self.rest.not_searched.contains(*key);
        let keys = listed.iter().map(|file| &file.key);
        let unread = keys.filter(has_no_text).filter(is_searched).cloned();
        self.rest.unread = unread.collect();
    }

    /// The files of this tree as they are now.
    pub fn list(&self, root: &Path) -> std::io::Result<Listing> {
        if self.scip {
            // What else is in the tree is not something the indexer had read,
            // and what it had read need not be in a language there is a parser
            // for here.
            std::fs::metadata(root)?;
            let files = files_named(root, self.files.par_iter().map(|(key, _)| key));
            return Ok(Listing {
                files,
                ..Default::default()
            });
        }
        source_files(root)
    }

    /// The keys of the files whose text is not what it was, sorted.
    fn compare(&mut self, root: &Path) -> std::io::Result<Vec<String>> {
        if self.outside {
            return Err(std::io::Error::other(
                "it is not there, outside the workspace or left out of it, and a saved index is not a reason to read there. Run 'axiom scan' in that directory and ask from there",
            ));
        }
        let Listing {
            files: now, rest, ..
        } = self.list(root)?;
        self.keep(&now, rest);
        // All of them, since one that was gone before the index was loaded has
        // not been seen and is not there now either.
        if now == self.seen && now.len() == self.files.len() {
            return Ok(Vec::new());
        }

        let before: HashMap<&str, &SourceFile> =
            self.seen.iter().map(|f| (f.key.as_str(), f)).collect();
        let present: HashSet<&str> = now.iter().map(|f| f.key.as_str()).collect();
        let mut changed: Vec<String> = now
            .par_iter()
            .filter(|file| before.get(file.key.as_str()) != Some(file))
            .filter(|file| {
                let text = source_in(&file.path);
                self.files.get(&file.key) != Some(&digest(text.as_deref()))
            })
            .map(|file| file.key.clone())
            .collect();
        changed.extend(
            self.files
                .keys()
                .filter(|key| !present.contains(key.as_str()))
                .cloned(),
        );
        changed.sort();
        if changed.is_empty() {
            self.seen = now;
        }
        Ok(changed)
    }
}
