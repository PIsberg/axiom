//! Which symbol the code on a line belongs to.
//!
//! A name that a file mentions is charged to the last symbol declared above it,
//! which is all that can be said when a parser gives nothing but the lines that
//! declarations start on. It is wrong after a nested function, and wrong for code
//! that is in no function: what a `beforeEach` calls was charged to the test
//! above it. A parser that knows more records it here.

use crate::AstIndex;
use crate::go;
use crate::jvm_names;
use crate::python::{READ, names, settle};
use crate::rust;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Who the code on some lines, from `first` to `last` and counted from zero,
/// belongs to.
#[derive(Debug)]
pub(crate) struct Extent {
    pub first: usize,
    pub last: usize,
    pub owner: Owner,
}

#[derive(Debug)]
pub(crate) enum Owner {
    Symbol {
        key: String,
        /// The symbol that runs this one whenever it runs itself, though nothing
        /// in it need be a call: what a function is nested in, or the type an
        /// accessor is of. What this one uses, that one uses.
        part_of: Option<String>,
    },
    /// What is run for every test whose key starts with `tests`. `symbol` is the
    /// key of the code itself, where it has one, and has what it mentions as well.
    SetUp {
        tests: String,
        symbol: Option<String>,
    },
    /// An import, which names things and uses none.
    Nobody,
}

impl Owner {
    /// The symbol that the code is, where it is one.
    fn key(&self) -> Option<&str> {
        match self {
            Self::Symbol { key, .. } => Some(key),
            Self::SetUp { symbol, .. } => symbol.as_deref(),
            Self::Nobody => None,
        }
    }
}

/// Extents opened and closed while the lines of a file are gone through.
struct Open<'a> {
    /// By where they start, an outer one before an inner.
    waiting: std::iter::Peekable<std::vec::IntoIter<&'a Extent>>,
    around: Vec<&'a Extent>,
}

/// Whom to charge what a line mentions to.
#[derive(Default)]
struct Charged<'a> {
    symbols: Vec<&'a str>,
    tests: Option<&'a str>,
}

/// An outer one before an inner. Of two on the same lines the one recorded last is
/// inside.
fn in_order(extents: &[Extent]) -> Vec<&Extent> {
    let mut all: Vec<&Extent> = extents.iter().collect();
    all.sort_by_key(|e| (e.first, std::cmp::Reverse(e.last)));
    all
}

/// Of two symbols that have a line in common, the one that is not charged with what is
/// on it, and the one that is. `const a = f(), b = g();` has both on one line, and so
/// has `a, b = f()`.
fn on_one_line(extents: &[Extent]) -> Vec<(&str, &str)> {
    let mut pairs = Vec::new();
    // Each with the line on which it was last found to have another one.
    let mut around: Vec<(&Extent, Option<usize>)> = Vec::new();
    for next in in_order(extents) {
        let line = next.first;
        while around.last().is_some_and(|(e, _)| e.last < line) {
            around.pop();
        }
        let of_line = around.iter_mut().rev();
        let of_line =
            of_line.take_while(|(e, on)| (e.first == line || e.last == line) && *on != Some(line));
        for (other, on) in of_line {
            *on = Some(line);
            if let (Some(other), Some(next)) = (other.owner.key(), next.owner.key())
                && other != next
            {
                pairs.push((other, next));
            }
        }
        around.push((next, None));
    }
    pairs
}

impl<'a> Open<'a> {
    fn of(extents: &'a [Extent]) -> Self {
        Self {
            waiting: in_order(extents).into_iter().peekable(),
            around: Vec::new(),
        }
    }

    /// Drop what ended before `line`. One that ended and has another on top of it
    /// stays until that one ends, and is never the innermost before then.
    fn close_before(&mut self, line: usize) {
        while self.around.last().is_some_and(|e| e.last < line) {
            self.around.pop();
        }
    }

    /// Who a line belongs to, or `None` when that was not recorded. Lines have to
    /// be asked for in order.
    fn at(&mut self, line: usize) -> Option<Charged<'a>> {
        while let Some(next) = self.waiting.next_if(|e| e.first <= line) {
            self.close_before(next.first);
            self.around.push(next);
        }
        self.close_before(line);

        let mut charged = Charged::default();
        let mut inside = self.around.iter().rev();
        let mut innermost = inside.next()?;
        loop {
            match &innermost.owner {
                Owner::Nobody => break,
                Owner::SetUp { tests, symbol } => {
                    charged.symbols.extend(symbol.as_deref());
                    charged.tests = Some(tests);
                    break;
                }
                Owner::Symbol { key, part_of } => {
                    charged.symbols.push(key);
                    let Some(whole) = part_of else { break };
                    let outer = inside.find(|e| match &e.owner {
                        Owner::Symbol { key, .. } => key == whole,
                        Owner::SetUp { symbol, .. } => symbol.as_ref() == Some(whole),
                        Owner::Nobody => false,
                    });
                    match outer {
                        Some(outer) => innermost = outer,
                        None => break,
                    }
                }
            }
        }
        Some(charged)
    }
}

/// How many names each of several symbols is given.
pub(crate) const MOST_SHARED: usize = 1_000;

/// Give every one of `takers` all of `taken`. When those are more than `most` the first
/// gets them, and the others all that the first has.
pub(crate) fn share(
    most: usize,
    takers: &[&str],
    taken: &[String],
    mut add: impl FnMut(&str, &str),
) {
    let Some(first) = takers.iter().min() else {
        return;
    };
    for taker in takers {
        if taken.len() > most && taker != first {
            add(taker, &format!("{first}::"));
            continue;
        }
        for one in taken {
            add(taker, one);
        }
    }
}

impl AstIndex {
    pub(crate) fn record_extents(&self, file: &str, mut extents: Vec<Extent>) {
        extents.retain(|extent| match &extent.owner {
            Owner::Symbol { key, .. } => Self::fits(key),
            Owner::SetUp { tests, .. } => Self::fits(tests),
            _ => true,
        });
        self.extents
            .write()
            .unwrap()
            .entry(file.to_string())
            .or_default()
            .extend(extents);
    }

    /// Turn the names each file mentioned into dependencies of the symbols that
    /// mentioned them.
    ///
    /// Runs once the whole tree has been read, because a file that references a
    /// symbol defined in a file scanned later cannot be resolved when it is
    /// read. A reference is kept only when some indexed symbol answers to that
    /// name: the point is a graph between things this index knows about, not a
    /// record of every word in the source.
    ///
    /// Attribution is by line, by the extents the parser recorded, and by the
    /// last declaration above where it recorded none. The error that makes is
    /// charging a sibling rather than charging all forty tests in the file.
    pub(crate) fn resolve_reference_edges(&self) {
        *self.loads.write().unwrap() = None;
        let mut pending = std::mem::take(&mut *self.pending_refs.write().unwrap());
        let extents = std::mem::take(&mut *self.extents.write().unwrap());
        let jvm_files = std::mem::take(&mut *self.jvm_files.write().unwrap());
        let modules = std::mem::take(&mut *self.modules.write().unwrap());
        let go_files = std::mem::take(&mut *self.go_files.write().unwrap());
        let rust_files = std::mem::take(&mut *self.rust_files.write().unwrap());
        for file in extents.keys() {
            pending.entry(file.clone()).or_default();
        }
        if pending.is_empty() && go_files.is_empty() && rust_files.is_empty() {
            return;
        }

        let mut nodes = self.nodes.write().unwrap();
        let mut settled = settle(&mut nodes, &modules);
        let known: HashSet<&str> = nodes.keys().map(|k| Self::simple_name_of(k)).collect();
        let root = self.scan_root.read().unwrap().clone();
        if !go_files.is_empty() {
            settled.extend(go::settle(&go_files, root.as_deref(), &known));
        }
        if !rust_files.is_empty() {
            settled.extend(rust::settle(&rust_files, root.as_deref()));
        }
        let file_syms = self.file_to_symbols.read().unwrap();
        let lines = self.symbol_lines.read().unwrap();
        type Added = HashMap<String, HashSet<String>>;
        let put = |added: &mut Added, symbol: &str, name: &str| {
            // A symbol does not depend on itself. A test can have the name of
            // what it tests for its title, and does.
            let titled = nodes.get(symbol).is_some_and(Self::is_titled);
            // In Python what is meant was looked up, so its own name is that of another one:
            // `def stop(): manager.stop()`.
            let is_python = || {
                let file = symbol.split_once("::").map_or(symbol, |(file, _)| file);
                Self::extension_of(file) == "py"
            };
            let is_other = Self::simple_name_of(symbol) != name || is_python();
            if titled || is_other && symbol != name {
                let names = match added.get_mut(symbol) {
                    Some(names) => names,
                    None => added.entry(symbol.to_string()).or_default(),
                };
                if !names.contains(name) {
                    names.insert(name.to_string());
                }
            }
        };

        let properties = modules.values().flat_map(|module| &module.properties);
        let mut properties: HashSet<&str> = properties.map(String::as_str).collect();
        // A method that is not called where it is named is handed on, for something else to call.
        for (key, _) in nodes.iter().filter(|(_, node)| node.kind == "method") {
            if let Some((file, name)) = key.split_once("::")
                && Self::extension_of(file) == "py"
                && let Some((_, name)) = name.rsplit_once("::")
            {
                properties.insert(name);
            }
        }
        let mut added = Added::new();
        for (symbol, name) in &settled {
            put(&mut added, symbol, name);
        }

        // What another scan read counts as well, since a tree can be scanned in parts.
        let files = file_syms.keys().chain(modules.keys());
        let files = files.filter(|file| Self::extension_of(file) == "py");
        let files: BTreeSet<String> = files.cloned().collect();
        let files: Vec<String> = files.into_iter().collect();
        let python = names::Tree::of(&modules, &nodes, &files);

        let of_file = |(file, refs): (String, Vec<(usize, String)>)| {
            let uses = python.uses_of(&file);
            let refs = refs.iter().map(|(line, name)| (*line, name.as_str()));
            let uses = uses.iter().map(|(line, name)| (*line, &**name));
            let mut refs: Vec<(usize, &str)> = refs.chain(uses).collect();
            let mut added = Added::new();
            let mut add = |symbol: &str, name: &str| put(&mut added, symbol, name);
            let symbols = file_syms.get(&file).map_or(&[][..], |s| s.as_slice());
            let tests_under = |prefix: &str| {
                let tests = symbols.iter().filter(|s| s.starts_with(prefix));
                let is_test = |s: &&String| nodes.get(*s).is_some_and(|n| n.kind == "test");
                tests
                    .filter(is_test)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
            };
            let extents = extents.get(&file).map_or(&[][..], |e| e.as_slice());
            for extent in extents {
                if let Owner::Symbol {
                    key,
                    part_of: Some(whole),
                } = &extent.owner
                {
                    add(whole, key);
                }
            }
            for (one, other) in on_one_line(extents) {
                add(one, &format!("{other}::"));
            }

            // Symbols of this file, ordered by where they start, so the owner
            // of a line is a binary search rather than a scan.
            let mut declared: Vec<(usize, &String)> = symbols
                .iter()
                .filter_map(|s| lines.get(s).map(|ls| (s, ls)))
                .flat_map(|(s, ls)| ls.iter().map(move |l| (*l, s)))
                .collect();
            declared.sort();

            refs.retain_mut(|(_, name)| {
                if let Some(read) = name.strip_prefix(READ) {
                    *name = read;
                    return properties.contains(read);
                }
                // One with a `::` in it is a key, by who looked it up.
                known.contains(*name) || name.contains("::")
            });
            refs.sort();
            refs.dedup();
            let mut open = Open::of(extents);
            // What set-up code mentions, by which tests it runs for.
            let mut set_up: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
            for (line, name) in refs {
                if let Some(charged) = open.at(line) {
                    for symbol in charged.symbols {
                        add(symbol, name);
                    }
                    if let Some(tests) = charged.tests {
                        set_up.entry(tests).or_default().insert(name);
                    }
                    continue;
                }
                // Above the first declaration is the file's preamble.
                if let Some(above) = declared.partition_point(|(l, _)| *l <= line).checked_sub(1) {
                    add(declared[above].1, name);
                }
            }
            for (tests, names) in set_up {
                let names: Vec<String> = names.into_iter().map(str::to_string).collect();
                share(MOST_SHARED, &tests_under(tests), &names, &mut add);
            }
            added
        };
        // No file has a part in what another one mentions.
        let parts: Vec<Added> = pending.into_par_iter().map(of_file).collect();
        for (symbol, names) in parts.into_iter().flatten() {
            added.entry(symbol).or_default().extend(names);
        }

        if !jvm_files.is_empty() {
            let hierarchy = self.type_hierarchy.read().unwrap();
            let settled = jvm_names::settle(&nodes, &jvm_files, &file_syms, &hierarchy);
            drop(hierarchy);
            for (key, names) in settled.dependencies {
                if let Some(node) = nodes.get_mut(&key) {
                    node.dependencies = names;
                }
            }
            for key in settled.only_hold_tests {
                if let Some(node) = nodes.get_mut(&key) {
                    node.kind = "class".to_string();
                }
            }
            let turned = |pairs: &[(String, String)]| -> Vec<(String, String)> {
                pairs.iter().map(|(a, b)| (b.clone(), a.clone())).collect()
            };
            Self::add_all(&self.interface_implementors, turned(&settled.extends));
            Self::add_all(&self.type_hierarchy, settled.extends);
            Self::add_all(&self.di_consumers, turned(&settled.injected));
            Self::add_all(&self.di_providers, settled.injected);
        }

        for (symbol, names) in added {
            if let Some(node) = nodes.get_mut(&symbol) {
                let mut fresh: Vec<String> = names
                    .into_iter()
                    .filter(|n| !node.dependencies.contains(n))
                    .collect();
                fresh.sort();
                // The node's hash is left as parsed. It covers the declaration
                // and the imports the parser saw; a resolved edge is derived
                // from that same text, so a caller that adds a call changes the
                // caller's own hash already.
                node.dependencies.extend(fresh);
            }
        }
    }

    /// Whether a test is named by a title, `it('adds up', ...)`, and not by an
    /// identifier: whether what declares it is itself a call.
    pub(crate) fn is_titled(node: &axiom_proto::AstNode) -> bool {
        let file = node.symbol_path.split("::").next().unwrap_or("");
        let ext = Self::extension_of(file);
        let called = |signature: &str| {
            let after = signature.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_');
            after.len() < signature.len() && after.trim_start().starts_with(['(', '.', '<'])
        };
        node.kind == "test"
            && (Self::C_FAMILY.contains(&ext) || Self::SCRIPT.contains(&ext))
            && node.signature.as_deref().is_some_and(called)
    }

    /// The keys `name` can stand for, in no order.
    ///
    /// Any text can be a title, also the name of the function that is tested, or
    /// one that ends in it after a dot or a slash. So a title counts only when
    /// nothing that is declared by that name does, and only as a whole.
    pub(crate) fn keys_named<'a>(
        nodes: &'a HashMap<String, axiom_proto::AstNode>,
        name: &str,
    ) -> Vec<&'a String> {
        let (titled, declared): (Vec<_>, Vec<_>) = nodes
            .iter()
            .filter(|(key, _)| Self::is_suffix_match(key, name))
            .partition(|(_, node)| Self::is_titled(node));
        let keys = |found: Vec<(&'a String, &axiom_proto::AstNode)>| {
            found.into_iter().map(|(key, _)| key).collect()
        };
        if !declared.is_empty() {
            return keys(declared);
        }
        let whole = |key: &str| {
            key.strip_suffix(name).is_none_or(|before| {
                before.is_empty()
                    || before.ends_with("::")
                    || (before.ends_with('/') && name.contains("::"))
            })
        };
        keys(titled.into_iter().filter(|(key, _)| whole(key)).collect())
    }

    /// What a caller can write to mean the symbol with this key: the key, its
    /// last name, and for what runs without being named the name of its type. Nobody
    /// writes `__init__` or `__enter__`. What is in a Java type goes by that type, whose
    /// key a caller there has.
    pub(crate) fn names_of(key: &str) -> Vec<&str> {
        let mut names = vec![key];
        if let Some((of, _)) = key.split_once("::")
            && !Self::is_file_keyed(of)
        {
            names.push(of);
        }
        let simple = Self::simple_name_of(key);
        if !names.contains(&simple) {
            names.push(simple);
        }
        if let Some((of, last)) = key.rsplit_once("::")
            && (last == "constructor"
                || last.starts_with('~')
                || (last.starts_with("__") && last.ends_with("__")))
        {
            // By its key as well, where that is what is known about whoever uses it.
            names.extend(of.contains("::").then_some(of));
            names.push(Self::simple_name_of(of));
        }
        names
    }
}
