//! Which tests of Python can load a file that is there for tests.
//!
//! A helper in a test file, `_run` or `encode`, has the name of something that the program calls
//! on a value nobody knows the type of. Through that a change led from the program into the
//! helper, and from there to the tests that use it, in one file after another: in a project of
//! 2,108 tests to 1,985 of them for the median function. The program can only have got such a
//! helper from a test that loads it. So what is in a file for tests counts for the tests that
//! can load that file, and for those that say they load something and not what.

use super::{Language, Loads, Reader, Root, Unit};
use crate::AstIndex;
use crate::tokens::Kind;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, RwLock};

/// Files with tests in them.
pub(crate) type Group = BTreeSet<Unit>;

/// What is known about the tests of Python.
#[derive(Default)]
pub(super) struct Python {
    /// The files that are there for tests.
    apart: HashSet<Unit>,
    /// The files with a test in them, each with its tests, and those of them that can load
    /// anything.
    tests: HashMap<Unit, Vec<String>>,
    open: HashSet<Unit>,
    /// Whether there are tests in other languages.
    has_others: bool,
    can_load: RwLock<HashMap<Unit, Arc<Group>>>,
    /// By its key, what a function calls or gives to a call, when it does no more than keep the
    /// rest of what it names.
    pub(super) runs: HashMap<String, HashSet<String>>,
}

impl Loads {
    /// The file, when it is one for tests in Python. What is in it is run by the tests that can
    /// load it and by no others, whatever is called the same elsewhere.
    pub(crate) fn apart(&self, file: &str) -> Option<Unit> {
        let unit = self.units.get(file)?;
        self.python.apart.contains(unit).then_some(*unit)
    }

    pub(crate) fn unit(&self, file: &str) -> Option<Unit> {
        self.units.get(file).copied()
    }

    /// The tests in a file of Python.
    pub(crate) fn tests_in(&self, unit: Unit) -> &[String] {
        self.python.tests.get(&unit).map_or(&[], Vec::as_slice)
    }

    /// Whether there are tests in another language than Python.
    pub(crate) fn has_others(&self) -> bool {
        self.python.has_others
    }

    /// The names of what this function runs, when it is known that it runs none of the others
    /// that it has. One that puts functions into a table while its file is loaded runs none.
    pub(crate) fn runs_of(&self, key: &str) -> Option<&HashSet<String>> {
        self.python.runs.get(key)
    }

    /// Whether these are all the files with a test.
    pub(crate) fn is_everybody(&self, files: &Group) -> bool {
        !self.python.has_others && files.len() == self.python.tests.len()
    }

    /// The files of Python with a test that can load this one.
    pub(crate) fn who_can_load(&self, unit: Unit) -> Arc<Group> {
        if let Some(known) = self.python.can_load.read().unwrap().get(&unit) {
            return known.clone();
        }
        let loaders = self.who_loads([unit]);
        let tests = self.python.tests.keys().copied().filter(|test| {
            self.python.open.contains(test) || loaders.has(*test, &self.paths[*test as usize])
        });
        let found = Arc::new(tests.collect::<Group>());
        let mut known = self.python.can_load.write().unwrap();
        known.entry(unit).or_insert(found).clone()
    }

    /// Notes which files of Python have tests, which are there for tests, and which of those
    /// say that they load something and not what.
    pub(super) fn read_python(
        &mut self,
        paths: &[String],
        open: impl Iterator<Item = Unit>,
        tests: HashMap<Unit, Vec<String>>,
        has_others: bool,
    ) {
        let is_apart = |(_, path): &(Unit, &String)| {
            Language::of(path) == Some(Language::Python) && AstIndex::is_for_tests(path)
        };
        let apart = (0..).zip(paths).filter(is_apart);
        self.python.apart = apart.map(|(unit, _)| unit).collect();
        let open = self.who_loads(open);
        let is_open = |test: &&Unit| open.has(**test, &paths[**test as usize]);
        self.python.open = tests.keys().filter(is_open).copied().collect();
        self.python.tests = tests;
        self.python.has_others = has_others;
    }
}

impl Reader<'_> {
    /// What the function at the top of the file runs that starts at `at` with its name, when it
    /// can run nothing else. It can when it calls what it was given or what it has put
    /// somewhere, or gives that away.
    pub(super) fn runs(&self, at: usize, functions: &HashSet<String>) -> Option<HashSet<String>> {
        let text = self.text;
        let first = self.next_line(at);
        let mut end = first;
        while end < text.tokens.len() && self.column(end) > 0 {
            end = self.next_line(end);
        }
        // What stands behind the header, on its line, is not looked at.
        if end == first {
            return None;
        }
        let mut own: HashSet<String> = (at + 1..first).filter_map(|i| text.name(i)).collect();
        // The lines that run with it. Those of a function in it do when that is called.
        let mut lines: Vec<usize> = Vec::new();
        let mut line = first;
        while line < end {
            let next = self.next_line(line);
            let def = line + usize::from(text.is_word(line, "async"));
            if text.is_word(def, "def") {
                own.extend(text.name(def + 1));
                let column = self.column(line);
                line = next;
                while line < end && self.column(line) > column {
                    line = self.next_line(line);
                }
                continue;
            }
            if text.is(line, '@') {
                if !(line..next).any(|i| text.is_word(i, "wraps")) {
                    return None;
                }
            } else {
                lines.extend(line..next);
            }
            line = next;
        }
        for i in lines.iter().copied() {
            let word = text.word(i).unwrap_or_default();
            if matches!(word.as_str(), "class" | "lambda") {
                return None;
            }
            if text.kind(i) == Some(Kind::Literal) {
                let token = &text.tokens[i];
                let raw = &text.raw[token.start..token.end];
                // The `f` in front of a string is a word of its own.
                let before = i.checked_sub(1).map(|i| &text.tokens[i]);
                let before = before.filter(|before| before.end == token.start);
                let mut prefix = before
                    .map_or(&[][..], |one| &text.raw[one.start..one.end])
                    .iter();
                if prefix.any(|c| matches!(c, 'f' | 'F' | 't' | 'T')) && raw.contains(&'(') {
                    return None;
                }
            }
            let is_part = i > 0 && text.is(i - 1, '.');
            let is_bound = text.is(i + 1, '=') && !text.is(i + 2, '=')
                || i > 0 && ["as", "for"].iter().any(|word| text.is_word(i - 1, word));
            if is_bound && !is_part {
                own.insert(word);
            }
        }
        for i in lines.iter().copied() {
            if !text.is(i, '(') {
                continue;
            }
            // What is called is a word, or it can be anything: `table[name]()`.
            if matches!(text.kind(i - 1), Some(Kind::Mark(')' | ']'))) {
                return None;
            }
            if !self.is_call(i) {
                continue;
            }
            let Root::At(root) = self.roots[i - 1] else {
                if self.roots[i - 1] == Root::Text {
                    continue;
                }
                return None;
            };
            let root = text.word(root)?;
            let is_known = self.outside.contains(&root)
                || self.ours.contains(&root)
                || self.modules.contains(&root)
                || functions.contains(&root);
            if !is_known || own.contains(&root) {
                return None;
            }
        }
        let mut names: HashSet<String> = HashSet::new();
        for run in lines.chunk_by(|one, next| one + 1 == *next) {
            let found = self.names(run[0], run[run.len() - 1] + 1);
            names.extend(found.into_iter().map(|(_, name)| name));
        }
        names.is_disjoint(&own).then_some(names)
    }

    /// Whether the string at `i` is given to something that loads the module of that name.
    pub(super) fn is_loaded(&self, i: usize) -> bool {
        const BY_NAME: [&str; 5] = [
            "__import__",
            "import_module",
            "loadTestsFromName",
            "load_module",
            "run_module",
        ];
        let text = self.text;
        let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
        i > 1
            && text.is(i - 1, '(')
            && text
                .word(i - 2)
                .is_some_and(|word| BY_NAME.contains(&word.as_str()))
            && (text.is(i + 1, ')') || text.is(i + 1, ','))
            && self.literal(i).is_some_and(|name| {
                !name.is_empty() && !name.starts_with('.') && name.chars().all(is_name)
            })
    }

    /// Whether it loads code and does not say which.
    pub(super) fn loads_unknown(&self) -> bool {
        const LOADS: [&str; 15] = [
            "SourceFileLoader",
            "__import__",
            "discover",
            "exec",
            "exec_module",
            "import_module",
            "iter_modules",
            "loadTestsFromName",
            "loadTestsFromNames",
            "load_module",
            "load_source",
            "run_module",
            "run_path",
            "spec_from_file_location",
            "walk_packages",
        ];
        // What pytest has for the tests of plugins, which writes tests and runs them.
        const OF_PLUGINS: [&str; 2] = ["pytester", "testdir"];
        let text = self.text;
        (0..text.tokens.len()).any(|i| {
            let word = text.word(i).unwrap_or_default();
            if OF_PLUGINS.contains(&word.as_str()) {
                return true;
            }
            if !text.is(i + 1, '(') {
                return false;
            }
            // `pytest.main` runs whatever is there.
            if word == "main" && i > 1 && text.is_word(i - 2, "pytest") {
                return !self.runs_itself(i);
            }
            LOADS.contains(&word.as_str()) && !self.is_loaded(i + 2)
        })
    }

    /// Whether the `main` at `i` is told the file that it is in, `pytest.main([__file__, "-v"])`.
    fn runs_itself(&self, i: usize) -> bool {
        self.text.is(i + 1, '(') && self.text.is(i + 2, '[') && self.text.is_word(i + 3, "__file__")
    }
}
