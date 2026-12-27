//! What a declaration in a Java, Kotlin or Scala file uses, as far as the file says.
//!
//! A method that calls a helper beside it uses what the helper does, and a test
//! uses what is run before it. So the pieces of a file are followed by the names
//! they have in it, and what they mention of other files is what a declaration
//! depends on. A name that more than one piece has means all of them: a type too
//! many costs a test run, and one too few hides a test.

use crate::tokens::Text;
use crate::{AstIndex, in_key_order};
use axiom_proto::AstNode;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A type, a method, a field or a block.
#[derive(Default)]
pub(crate) struct Unit {
    /// What the file calls it. Nothing for what is only run.
    pub(crate) names: Vec<String>,
    /// The type it is in, as a place in the list of units.
    pub(crate) of: Option<usize>,
    /// For a type, where its body starts.
    pub(crate) body: Option<usize>,
    /// Whether it runs for each test of its type, whatever the test mentions.
    pub(crate) runs_first: bool,
    pub(crate) is_test: bool,
    /// Where it is in the text, and where in that its annotations end.
    pub(crate) span: (usize, usize),
    pub(crate) declared: usize,
}

/// What a file calls something that another one declares.
#[derive(Default)]
pub(crate) struct Import {
    /// `a.Gate`, `a.Gate.open` or `a.*`.
    pub(crate) path: String,
    /// The last part of that, or what the file calls it instead. Nothing for `*`.
    pub(crate) name: Option<String>,
}

impl Import {
    /// What it stands for: the last types in its path, in short and in full, and the
    /// function that it ends in. Nobody has types in types in more types than that.
    fn means(&self) -> Vec<String> {
        let parts: Vec<&str> = self.path.split('.').collect();
        let mut found = Vec::new();
        for (i, part) in parts.iter().enumerate().skip(parts.len().saturating_sub(6)) {
            let is_last = i + 1 == parts.len();
            if part.starts_with(char::is_uppercase) || (is_last && *part != "*") {
                found.push(part.to_string());
                found.push(parts[..=i].join("."));
            }
        }
        found
    }
}

/// What a method, a field or several fields in one statement give to who calls or reads
/// them. Kept as two lists, because each name with each type takes the product of them.
#[derive(Default)]
pub(crate) struct Given {
    pub(crate) names: Vec<String>,
    pub(crate) types: Vec<String>,
}

pub(crate) struct Uses<'a> {
    units: &'a [Unit],
    /// The names in the file that can matter, by where they are.
    words: Vec<(usize, usize)>,
    names: Vec<String>,
    ids: HashMap<String, usize>,
    /// Which units each of the names means.
    named: Vec<Vec<usize>>,
    /// What each type runs for its tests.
    first: HashMap<usize, Vec<usize>>,
    imported: HashMap<&'a str, Vec<String>>,
    /// What `import static a.Gate.*` brings, which can be used by any name.
    everywhere: Vec<String>,
    /// All imports as they are written.
    imports: &'a [Import],
    text: &'a Text,
    /// How many more words may be looked at.
    steps: usize,
    /// How many more names may be given to the declarations of this file for what they
    /// do not mention themselves.
    names_left: usize,
    /// Whether the last declaration asked about would have taken more than were left.
    pub(crate) was_cut: bool,
    found: Marked,
    seen: Marked,
}

/// Some of the numbers up to a limit. Emptying it costs nothing, and there is one
/// for every method of a file.
#[derive(Default)]
struct Marked {
    /// In which round each number was added last.
    rounds: Vec<u32>,
    round: u32,
    all: Vec<usize>,
}

impl Marked {
    fn up_to(limit: usize) -> Self {
        Self {
            rounds: vec![0; limit],
            round: 1,
            all: Vec::new(),
        }
    }

    fn clear(&mut self) {
        self.round += 1;
        self.all.clear();
    }

    fn insert(&mut self, one: usize) -> bool {
        let is_new = self.rounds[one] != self.round;
        if is_new {
            self.rounds[one] = self.round;
            self.all.push(one);
        }
        is_new
    }
}

/// What a name ends in that is called or read, whatever it is that has it. It is for
/// `known_names` to say what type comes out of that.
const CALLED: &str = "()";

/// The most words that are looked at for one file, and the most names that its
/// declarations get.
///
/// A file in which everything uses everything would take the square of its size. Of
/// 6,000 files this was tried on, the JDK's `Collections` takes the most steps, 10
/// million, and javac's `JCTree` the most names, 700,000. A limit in proportion to the
/// file, 200 steps for each word, cut 2,600 methods of the JDK short.
const MOST_STEPS: usize = 50_000_000;
const MOST_NAMES: usize = 3_000_000;

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The words of a text, with where they start.
fn words(text: &[char]) -> impl Iterator<Item = (usize, &[char])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        while at < text.len() && !in_name(text[at]) {
            at += 1;
        }
        let start = at;
        while at < text.len() && in_name(text[at]) {
            at += 1;
        }
        (start < at).then(|| (start, &text[start..at]))
    })
}

impl<'a> Uses<'a> {
    /// `calls` is whether a function can be declared outside a type, and then be
    /// called by nothing but its name.
    pub(crate) fn of(
        text: &'a Text,
        units: &'a [Unit],
        imports: &'a [Import],
        calls: bool,
    ) -> Self {
        let mut imported: HashMap<&str, Vec<String>> = HashMap::new();
        let mut everywhere = Vec::new();
        for import in imports {
            match &import.name {
                Some(name) => imported.entry(name).or_default().extend(import.means()),
                None => everywhere.extend(import.means()),
            }
        }
        let known: HashSet<&str> = units
            .iter()
            .flat_map(|unit| unit.names.iter().map(String::as_str))
            .chain(imported.keys().copied())
            .collect();

        let mut ids: HashMap<String, usize> = HashMap::new();
        let mut names = Vec::new();
        let mut found = Vec::new();
        let mut add = |at: usize, word: String| {
            let id = *ids.entry(word).or_insert_with_key(|word| {
                names.push(word.clone());
                names.len() - 1
            });
            found.push((at, id));
        };
        for (at, word) in words(&text.code) {
            let end = at + word.len();
            let next = text.code[end..].iter().find(|c| **c != ' ');
            let is_called = text.code[..at].ends_with(&[':', ':'])
                || matches!(next, Some('('))
                || (calls && matches!(next, Some('{' | '<')));
            let word: String = word.iter().collect();
            if word.starts_with(char::is_uppercase) {
                add(at, word);
                continue;
            }
            if is_called || text.code[..at].ends_with(&['.']) {
                add(at, format!("{word}{CALLED}"));
            }
            if known.contains(word.as_str()) || (calls && is_called) {
                add(at, word);
            }
        }

        let mut named: Vec<Vec<usize>> = vec![Vec::new(); names.len()];
        let mut first: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, unit) in units.iter().enumerate() {
            for name in &unit.names {
                if let Some(id) = ids.get(name) {
                    named[*id].push(i);
                }
            }
            if let Some(of) = unit.of.filter(|_| unit.runs_first) {
                first.entry(of).or_default().push(i);
            }
        }
        Self {
            steps: MOST_STEPS,
            names_left: MOST_NAMES,
            was_cut: false,
            found: Marked::up_to(names.len()),
            seen: Marked::up_to(units.len()),
            units,
            words: found,
            names,
            ids,
            named,
            first,
            imported,
            everywhere,
            imports,
            text,
        }
    }

    /// What one of the units depends on, in order. A type has what its file imports, too.
    pub(crate) fn by(&mut self, unit: usize) -> Vec<String> {
        let one = &self.units[unit];
        let is_type = one.body.is_some();
        self.was_cut = false;
        self.found.clear();
        self.seen.clear();
        if is_type {
            // It stands for all that is in it.
            for at in self.between(one.span) {
                self.found.insert(self.words[at].1);
            }
        } else {
            // Its own type is no detour to all that is in it.
            let mut around = one.of;
            while let Some(i) = around {
                self.seen.insert(i);
                around = self.units[i].of;
            }
            self.follow(unit);
        }

        let mut deps = self.meant_by_found();
        let mut around = one.of.filter(|_| !is_type);
        while let Some(i) = around {
            deps.extend(self.units[i].names.iter().cloned());
            around = self.units[i].of;
        }
        let imports = if is_type { self.imports.len() } else { 0 };
        if self.may_name(self.everywhere.len() + imports) {
            deps.extend(self.everywhere.iter().cloned());
            let imports = self.imports[..imports].iter();
            deps.extend(imports.map(|import| import.path.clone()));
        }
        if is_type {
            for name in &one.names {
                deps.remove(name);
            }
        }
        deps.into_iter().collect()
    }

    /// Everything that the file mentions.
    pub(crate) fn all(&self) -> Vec<String> {
        let all: Vec<usize> = (0..self.names.len()).collect();
        let mut deps = self.meant(&all);
        deps.extend(self.everywhere.iter().cloned());
        deps.extend(self.imports.iter().map(|import| import.path.clone()));
        deps.into_iter().collect()
    }

    /// What the names that were found stand for, or only the names when that would be
    /// too many: a hundred imports can end in one name.
    fn meant_by_found(&mut self) -> BTreeSet<String> {
        let names = self.found.all.iter().map(|id| self.names[*id].as_str());
        let means = names.filter_map(|name| self.imported.get(name));
        let count = means.map(Vec::len).sum();
        if self.may_name(count) {
            return self.meant(&self.found.all);
        }
        let names = self.found.all.iter().map(|id| self.names[*id].clone());
        names.collect()
    }

    /// What the names stand for in this file.
    fn meant(&self, names: &[usize]) -> BTreeSet<String> {
        let mut deps = BTreeSet::new();
        for id in names {
            let name = &self.names[*id];
            match self.imported.get(name.as_str()) {
                Some(means) => deps.extend(means.iter().cloned()),
                None => {
                    deps.insert(name.clone());
                }
            }
        }
        deps
    }

    /// The type around all that is around one of the units.
    pub(crate) fn outermost(&self, unit: usize) -> Option<&str> {
        let mut around = self.units[unit].of?;
        while let Some(of) = self.units[around].of {
            around = of;
        }
        self.units[around].names.first().map(String::as_str)
    }

    /// Which of the words are between two places in the text.
    fn between(&self, (from, to): (usize, usize)) -> std::ops::Range<usize> {
        let first = self.words.partition_point(|(at, _)| *at < from);
        first..self.words.partition_point(|(at, _)| *at < to).max(first)
    }

    /// Whether `count` more things may be looked at.
    ///
    /// When they may not, a method has only what it says itself, and the caller has to
    /// take all that its type has for what is missing.
    fn step(&mut self, count: usize) -> bool {
        let is_left = self.steps > count;
        self.was_cut |= !is_left;
        self.steps = self.steps.saturating_sub(count + 1);
        is_left
    }

    /// Whether `count` more names may be given.
    fn may_name(&mut self, count: usize) -> bool {
        let is_left = self.names_left >= count;
        self.was_cut |= !is_left;
        self.names_left = self.names_left.saturating_sub(count);
        is_left
    }

    /// Find what a method mentions, what the headers around it do, and what the units
    /// that any of it means mention.
    fn follow(&mut self, unit: usize) {
        let one = &self.units[unit];
        // What it says itself is the first to be read, and read in any case: no two
        // methods share a line, so that takes no longer than the file.
        let own = one.span;
        let mut ranges = Vec::new();
        let mut waiting: Vec<usize> = Vec::new();
        let mut around = one.of;
        while let Some(i) = around {
            let of = &self.units[i];
            ranges.push((of.span.0, of.body.unwrap_or(of.span.1)));
            let count = self.first.get(&i).map_or(0, Vec::len);
            if one.is_test && self.step(count) {
                waiting.extend(self.first.get(&i).into_iter().flatten());
            }
            around = of.of;
        }
        if one.is_test {
            waiting.extend(self.named_in_annotations(one));
        }
        self.seen.insert(unit);
        ranges.push(own);
        loop {
            while let Some(range) = ranges.pop() {
                let words = self.between(range);
                let already = self.found.all.len();
                if !self.step(words.len()) && range != own {
                    return;
                }
                for at in words {
                    let id = self.words[at].1;
                    if !self.found.insert(id) {
                        continue;
                    }
                    let count = self.named[id].len();
                    if count > 0 && self.step(count) {
                        waiting.extend(&self.named[id]);
                    }
                }
                let more = self.found.all.len() - already;
                if range != own && !self.may_name(more) {
                    return;
                }
            }
            let Some(next) = waiting.pop() else {
                return;
            };
            if self.seen.insert(next) {
                ranges.push(self.units[next].span);
            }
        }
    }

    /// The units that the annotations of a test name in a string, as
    /// `@MethodSource("cases")` does, and those with the name of the test itself, which
    /// is where the cases come from when no string says so.
    fn named_in_annotations(&self, test: &Unit) -> Vec<usize> {
        let raw = &self.text.raw[test.span.0..test.declared.max(test.span.0)];
        words(raw)
            .map(|(_, word)| word.iter().collect::<String>())
            .chain(test.names.iter().cloned())
            .filter_map(|word| Some(&self.named[*self.ids.get(&word)?]))
            // A name that many units have says little, and there can be many tests.
            .flat_map(|units| units.iter().take(100))
            .copied()
            .collect()
    }
}

/// What the declarations of a whole tree say about a name.
pub(crate) struct Tree<'a> {
    pub(crate) nodes: &'a HashMap<String, AstNode>,
    /// The short name of every symbol.
    pub(crate) known: &'a HashSet<&'a str>,
    /// The functions that are in no type, by their names.
    functions: HashMap<&'a str, Vec<&'a str>>,
    /// What the methods and fields of a type give, by type and name.
    gives: HashMap<&'a str, BTreeMap<&'a str, Vec<&'a Given>>>,
    above: &'a HashMap<String, Vec<String>>,
}

/// How much is looked at for what the calls of one declaration give, and how many types
/// that can be. Of the 77,000 declarations in the JDK's compiler and one other project
/// none took a tenth of the first or was given more than 195.
///
/// It is for each on its own. What is left of a limit for all of them would depend on
/// which was first, and that on the threads.
const LOOKUPS: usize = 50_000;
const MOST_GIVEN: usize = 1_000;

impl<'a> Tree<'a> {
    pub(crate) fn of(
        nodes: &'a HashMap<String, AstNode>,
        known: &'a HashSet<&'a str>,
        gives: &'a HashMap<String, Vec<Given>>,
        above: &'a HashMap<String, Vec<String>>,
    ) -> Self {
        let mut functions: HashMap<&str, Vec<&str>> = HashMap::new();
        for (key, node) in in_key_order(nodes) {
            if let Some((owner, name)) = key.split_once("::")
                && node.kind == "function"
                && !AstIndex::is_file_keyed(owner)
            {
                functions.entry(name).or_default().push(key);
            }
        }
        let mut by_type: HashMap<&str, BTreeMap<&str, Vec<&Given>>> = HashMap::new();
        for (of, members) in gives {
            let of = by_type.entry(of).or_default();
            for given in members {
                for name in &given.names {
                    of.entry(name).or_default().push(given);
                }
            }
        }
        Self {
            nodes,
            known,
            functions,
            gives: by_type,
            above,
        }
    }

    /// The types that are a test by their name and only hold tests, each of which is
    /// in the index. They would stand for all of them.
    ///
    /// One that extends a type with tests in it runs those too, under its own name, and
    /// nothing else in the index says so.
    pub(crate) fn only_hold_tests(&self) -> Vec<String> {
        let mut with_tests: HashSet<&str> = HashSet::new();
        for (key, node) in self.nodes {
            if let Some((owner, _)) = key.split_once("::")
                && node.kind == "test"
                && !AstIndex::is_file_keyed(owner)
            {
                with_tests.insert(owner);
                with_tests.insert(owner.rsplit('.').next().unwrap_or(owner));
            }
        }
        let inherits = |key: &str| {
            let mut waiting = vec![key];
            let mut seen: HashSet<&str> = HashSet::from([key]);
            while let Some(of) = waiting.pop() {
                for parent in self.above.get(of).into_iter().flatten() {
                    if with_tests.contains(parent.as_str()) {
                        return true;
                    }
                    if seen.insert(parent) {
                        waiting.push(parent);
                    }
                }
            }
            false
        };
        let types = self.nodes.iter();
        types
            .filter(|(key, node)| node.kind == "test" && !key.contains("::"))
            // What is in it is in what it depends on, and a type in it can have the tests.
            .filter(|(key, node)| {
                let package = key.rsplit_once('.').map_or("", |(package, _)| package);
                let holds = |name: &String| {
                    !name.contains(['.', ':'])
                        && with_tests.contains(format!("{package}.{name}").trim_start_matches('.'))
                };
                with_tests.contains(key.as_str()) || node.dependencies.iter().any(holds)
            })
            .filter(|(key, _)| !inherits(key))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// What a Java, Kotlin or Scala declaration depends on, of what `uses` says: what
    /// some file here declares, and for a type what its file imports as well.
    ///
    /// And whether that is all. When its calls give too much, the caller has to add
    /// `all_given`.
    pub(crate) fn known_names<'b>(
        &'b self,
        key: &'b str,
        uses: &'b [String],
    ) -> (Vec<String>, bool) {
        let is_type = !key.contains("::");
        let mut kept: Vec<String> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::from([key]);
        let mut keep = |name| {
            if seen.insert(name) {
                kept.push(name.to_string());
            }
        };
        // The types that something here can be called on.
        let mut types: Vec<&str> = Vec::new();
        let mut calls: BTreeSet<&str> = BTreeSet::new();
        for name in uses {
            if let Some(name) = name.strip_suffix(CALLED) {
                calls.insert(name);
                continue;
            }
            if name.ends_with("::") {
                keep(name);
                continue;
            }
            for key in self.functions.get(name.as_str()).into_iter().flatten() {
                keep(key);
                types.push(AstIndex::simple_name_of(key));
            }
            // Java calls what is in Gate.kt and in no type there `GateKt.open()`.
            let file = name.strip_suffix("Kt");
            if let Some(file) = file.filter(|file| self.known.contains(file)) {
                keep(file);
                types.push(file);
            }
            let is_kept = if name.contains('.') {
                is_type || self.nodes.contains_key(name)
            } else {
                // Any other language here can have a function called `open`.
                name.starts_with(char::is_uppercase) && self.known.contains(name.as_str())
            };
            if is_kept {
                keep(name);
                types.push(name);
            }
        }
        let given = self.given_by(&calls, types);
        given.iter().flatten().for_each(|name| keep(name));
        (kept, given.is_some())
    }

    /// Every type that a call of anything gives.
    pub(crate) fn all_given(&self) -> BTreeSet<&str> {
        // Each only once, however many names it goes by.
        let mut had: HashSet<*const Given> = HashSet::new();
        let members = self.gives.values().flat_map(BTreeMap::values).flatten();
        let members = members.filter(|given| had.insert(std::ptr::from_ref(**given)));
        let types = members.flat_map(|given| &given.types).map(String::as_str);
        types.filter(|one| self.known.contains(one)).collect()
    }

    /// The types that the calls give, when each is made on any of `types` or on what
    /// another one gave. `door.check().verdict` mentions neither the report that is
    /// checked nor its verdict, and depends on both.
    ///
    /// Nothing when that is too much to look at or to keep.
    fn given_by<'b>(
        &'b self,
        calls: &BTreeSet<&str>,
        mut types: Vec<&'b str>,
    ) -> Option<Vec<&'b str>> {
        let mut seen: HashSet<&str> = types.iter().copied().collect();
        let mut given: Vec<&str> = Vec::new();
        let mut is_given: HashSet<&str> = HashSet::new();
        // Each only once, however many of its names are called.
        let mut had: HashSet<*const Given> = HashSet::new();
        let mut left = LOOKUPS;
        while let Some(of) = types.pop() {
            let parents = self.above.get(of).map_or(&[][..], Vec::as_slice);
            let members = self.gives.get(of);
            let count = members.map_or(0, |members| members.len().min(calls.len()));
            left = left.checked_sub(1 + parents.len() + count)?;
            // It can be declared by any type above.
            for parent in parents {
                if seen.insert(parent) {
                    types.push(parent);
                }
            }
            let Some(members) = members else {
                continue;
            };
            let called: Vec<&Vec<&Given>> = if calls.len() < members.len() {
                calls.iter().filter_map(|call| members.get(call)).collect()
            } else {
                let called = members.iter().filter(|(name, _)| calls.contains(*name));
                called.map(|(_, given)| given).collect()
            };
            for one in called.into_iter().flatten() {
                left = left.checked_sub(1)?;
                if !had.insert(std::ptr::from_ref(*one)) {
                    continue;
                }
                left = left.checked_sub(one.types.len())?;
                for gives in one.types.iter().filter(|t| self.known.contains(t.as_str())) {
                    if is_given.insert(gives) {
                        given.push(gives);
                    }
                    if seen.insert(gives) {
                        types.push(gives);
                    }
                }
                if given.len() > MOST_GIVEN {
                    return None;
                }
            }
        }
        Some(given)
    }
}
