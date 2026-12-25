//! Which symbol the code on a line belongs to.
//!
//! A name that a file mentions is charged to the last symbol declared above it,
//! which is all that can be said when a parser gives nothing but the lines that
//! declarations start on. It is wrong after a nested function, and wrong for code
//! that is in no function: what a `beforeEach` calls was charged to the test
//! above it. A parser that knows more records it here.

use crate::AstIndex;
use crate::jvm_uses::Tree;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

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
    /// key of the code itself, where it has one.
    SetUp {
        tests: String,
        symbol: Option<String>,
    },
    /// An import, which names things and uses none.
    Nobody,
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

impl<'a> Open<'a> {
    fn of(extents: &'a [Extent]) -> Self {
        let mut waiting: Vec<&Extent> = extents.iter().collect();
        // Stable, so of two on the same lines the one recorded last is inside.
        waiting.sort_by_key(|e| (e.first, std::cmp::Reverse(e.last)));
        Self {
            waiting: waiting.into_iter().peekable(),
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
                    let outer = inside
                        .find(|e| matches!(&e.owner, Owner::Symbol { key, .. } if key == whole));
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
        let mut pending = std::mem::take(&mut *self.pending_refs.write().unwrap());
        let extents = std::mem::take(&mut *self.extents.write().unwrap());
        let gives = std::mem::take(&mut *self.gives.write().unwrap());
        for file in extents.keys() {
            pending.entry(file.clone()).or_default();
        }
        if pending.is_empty() {
            return;
        }

        let mut nodes = self.nodes.write().unwrap();
        let known: HashSet<&str> = nodes.keys().map(|k| Self::simple_name_of(k)).collect();
        let file_syms = self.file_to_symbols.read().unwrap();
        let lines = self.symbol_lines.read().unwrap();
        let mut added: HashMap<String, HashSet<String>> = HashMap::new();
        let mut add = |symbol: &str, name: &str| {
            // A symbol does not depend on itself. A test can have the name of
            // what it tests for its title, and does.
            let titled = nodes.get(symbol).is_some_and(Self::is_titled);
            if titled || Self::simple_name_of(symbol) != name {
                let names = added.entry(symbol.to_string()).or_default();
                names.insert(name.to_string());
            }
        };

        for (file, mut refs) in pending {
            let symbols = file_syms.get(&file).map_or(&[][..], |s| s.as_slice());
            let tests_under = |prefix: &str| {
                let tests = symbols.iter().filter(|s| s.starts_with(prefix));
                let is_test = |s: &&String| nodes.get(*s).is_some_and(|n| n.kind == "test");
                tests.filter(is_test).collect::<Vec<_>>()
            };
            let extents = extents.get(&file).map_or(&[][..], |e| e.as_slice());
            for extent in extents {
                match &extent.owner {
                    Owner::Symbol {
                        key,
                        part_of: Some(whole),
                    } => add(whole, key),
                    Owner::SetUp {
                        tests,
                        symbol: Some(key),
                    } => {
                        for test in tests_under(tests) {
                            add(test, key);
                        }
                    }
                    _ => {}
                }
            }

            // Symbols of this file, ordered by where they start, so the owner
            // of a line is a binary search rather than a scan.
            let mut declared: Vec<(usize, &String)> = symbols
                .iter()
                .filter_map(|s| lines.get(s).map(|ls| (s, ls)))
                .flat_map(|(s, ls)| ls.iter().map(move |l| (*l, s)))
                .collect();
            declared.sort();

            refs.sort();
            refs.dedup();
            let mut open = Open::of(extents);
            for (line, name) in refs {
                if !known.contains(name.as_str()) {
                    continue;
                }
                if let Some(charged) = open.at(line) {
                    for symbol in charged.symbols {
                        add(symbol, &name);
                    }
                    for test in charged.tests.map(tests_under).into_iter().flatten() {
                        add(test, &name);
                    }
                    continue;
                }
                // Above the first declaration is the file's preamble.
                if let Some(above) = declared.partition_point(|(l, _)| *l <= line).checked_sub(1) {
                    add(declared[above].1, &name);
                }
            }
        }

        let mut kept: Vec<(String, (Vec<String>, bool))> = Vec::new();
        let mut no_tests: Vec<String> = Vec::new();
        let is_jvm = |file: &str| Self::JVM.contains(&Self::extension_of(file));
        if extents.keys().any(|file| is_jvm(file)) {
            let above = self.type_hierarchy.read().unwrap();
            let tree = Tree::of(&nodes, &known, &gives, &above);
            no_tests = tree.only_hold_tests();
            let files = extents.keys().filter(|file| is_jvm(file));
            let keys = files.filter_map(|file| file_syms.get(file)).flatten();
            let found: Vec<_> = keys.filter_map(|key| nodes.get_key_value(key)).collect();
            // On one thread this took longer than reading all files.
            kept = found
                .into_par_iter()
                .map(|(key, node)| (key.clone(), tree.known_names(key, &node.dependencies)))
                .collect();

            // The first of those whose calls give too much has all that any call gives,
            // and the others have what it has.
            let ran_out = kept.iter().filter(|(_, (_, is_all))| !is_all);
            if let Some(first) = ran_out.map(|(key, _)| key.clone()).min() {
                for (key, (names, is_all)) in &mut kept {
                    if *key == first {
                        let own: HashSet<String> = names.iter().cloned().collect();
                        let given = tree.all_given().into_iter();
                        let given = given.filter(|name| *name != first && !own.contains(*name));
                        names.extend(given.map(str::to_string));
                    } else if !*is_all {
                        names.push(format!("{first}::"));
                    }
                }
            }
        }
        for (key, (names, _)) in kept {
            if let Some(node) = nodes.get_mut(&key) {
                node.dependencies = names;
            }
        }

        for key in no_tests {
            if let Some(node) = nodes.get_mut(&key) {
                node.kind = "class".to_string();
            }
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
    /// last name, and for a constructor the name of its type. Nobody writes
    /// `__init__`.
    pub(crate) fn names_of(key: &str) -> Vec<&str> {
        let mut names = vec![key];
        let simple = Self::simple_name_of(key);
        if simple != key {
            names.push(simple);
        }
        if let Some((of, last)) = key.rsplit_once("::")
            && (matches!(last, "constructor" | "__init__" | "__new__") || last.starts_with('~'))
        {
            names.push(Self::simple_name_of(of));
        }
        names
    }
}
