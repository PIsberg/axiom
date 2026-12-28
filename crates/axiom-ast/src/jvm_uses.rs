//! What a declaration in a Java, Kotlin or Scala file uses, as far as the file says.
//!
//! A method that calls a helper beside it uses what the helper does, and a test
//! uses what is run before it. So the pieces of a file are followed by the names
//! they have in it, and what they mention of other files is what a declaration
//! depends on. A name that more than one piece has means all of them: a type too
//! many costs a test run, and one too few hides a test.

use crate::AstIndex;
use crate::jvm_names::{
    Above, BROUGHT, Brings, CARRIED, IMPORT, INHERITED, Language, MEMBER, STRING, Types, WHOLE,
    is_carried, with_above,
};
use crate::tokens::{Kind, Text};
use axiom_proto::AstNode;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

/// A type, a method, a field or a block.
#[derive(Default)]
pub(crate) struct Unit {
    /// What the file calls it. Nothing for what is only run.
    pub(crate) names: Vec<String>,
    /// The type it is in, as a place in the list of units.
    pub(crate) of: Option<usize>,
    /// For a type, where its body starts.
    pub(crate) body: Option<usize>,
    /// For a type, its key.
    pub(crate) key: Option<String>,
    /// Whether it extends something, and so can have types that the file does not say.
    pub(crate) extends: bool,
    /// Whether it runs for each test of its type, whatever the test mentions.
    pub(crate) runs_first: bool,
    pub(crate) is_test: bool,
    /// Whether it is a type that others carry as an annotation.
    pub(crate) is_annotation: bool,
    /// Where it is in the text, and where in that its annotations end.
    pub(crate) span: (usize, usize),
    pub(crate) declared: usize,
    /// Where a method says what it is called. That is no mention of others of the name.
    pub(crate) named_at: Option<usize>,
}

impl Unit {
    /// Where that starts which counts for whoever mentions it. What an annotation carries
    /// itself is for those who carry it.
    fn starts(&self) -> usize {
        match self.is_annotation {
            true => self.declared,
            false => self.span.0,
        }
    }
}

/// What a file calls something that another one declares.
#[derive(Default)]
pub(crate) struct Import {
    /// `a.Gate`, `a.Gate.open` or `a.*`.
    pub(crate) path: String,
    /// The last part of that, or what the file calls it instead. Nothing for `*`.
    pub(crate) name: Option<String>,
}

/// What a method, a field or several fields in one statement give to who calls or reads
/// them. Kept as two lists, because each name with each type takes the product of them.
#[derive(Default)]
pub(crate) struct Given {
    pub(crate) names: Vec<String>,
    pub(crate) types: Vec<String>,
}

/// Of a file, what its names can mean.
#[derive(Clone, Copy)]
pub(crate) struct Reading {
    pub(crate) language: Language,
    /// Whether something in a method extends a type, by a class without a name or one that
    /// is declared there.
    pub(crate) extends_inside: bool,
}

pub(crate) struct Uses<'a> {
    units: &'a [Unit],
    /// The names in the file that can matter, by where they are.
    words: Vec<(usize, usize)>,
    names: Vec<String>,
    /// Which units each of the names means.
    named: Vec<Rc<[usize]>>,
    /// Which of the words an annotation has in what it carries itself.
    brought: Vec<bool>,
    /// The imports that nothing but such a word is for.
    only_brought: HashSet<String>,
    /// The units by what the file calls them.
    by_name: HashMap<&'a str, Rc<[usize]>>,
    /// What each type runs for its tests.
    first: HashMap<usize, Vec<usize>>,
    /// The paths that each name is imported by.
    imported: HashMap<&'a str, Vec<&'a str>>,
    /// What `import static a.Gate.*` brings, which can be used by any name.
    everywhere: Vec<String>,
    /// All imports as they are written.
    imports: &'a [Import],
    language: Language,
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

/// Names with dots between them, up to the last one that was read.
struct Chain {
    /// Where that ends.
    end: usize,
    /// All of it as it is written. Nothing when it starts from a value, or is longer than
    /// anybody writes.
    text: String,
    parts: usize,
    /// The key of the type that it is in this file, or starts from.
    key: Option<String>,
    /// That type.
    unit: Option<usize>,
    /// Whether a type around it can inherit another one of that name.
    can_be_inherited: bool,
    /// Whether it went on from a type to something in it that is none.
    is_over: bool,
    /// Whether something carries it as an annotation, as far as the first name says.
    is_carried: bool,
}

/// How many types of one name are all gone through where that name is mentioned.
const MOST_OF_A_NAME: usize = 100;

/// How many names one in a file can have in front of it.
const MOST_PARTS: usize = 16;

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
/// How the type of an annotation is asked for that something carries.
const ITS_ANNOTATION: &str = "annotationType()";

/// The most words that are looked at for one file, and the most names that its
/// declarations get.
///
/// A file in which everything uses everything would take the square of its size. Of
/// 6,000 files this was tried on, the JDK's `Collections` takes the most steps, 10
/// million, and javac's `JCTree` the most names, 700,000. A limit in proportion to the
/// file, 200 steps for each word, cut 2,600 methods of the JDK short.
const MOST_STEPS: usize = 50_000_000;
const MOST_NAMES: usize = 3_000_000;
/// How long a name is, about, where one can be much longer.
const A_NAME: usize = 16;

fn is_upper(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

/// The first part of a name, and the rest with its dot.
pub(crate) fn head_of(name: &str) -> (&str, &str) {
    name.split_at(name.find('.').unwrap_or(name.len()))
}

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The types that the strings of a file name, with where each string is: `a.Gate`, and
/// `a/Gate` or `La/Gate;` as bytecode has it, wherever that is in a string. A type without
/// its package is one where it is put together with something, as in `ROOT + "Gate"`. Any
/// other word in a string is a word.
fn named_in_strings(text: &Text) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (i, token) in text.tokens.iter().enumerate() {
        if token.kind != Kind::Literal {
            continue;
        }
        let raw = &text.raw[token.start..token.end];
        let in_path = |c: &char| in_name(*c) || matches!(c, '.' | '/' | '$');
        for path in raw.split(|c| !in_path(c)).filter(|path| !path.is_empty()) {
            let is_all = path.len() + 2 == raw.len() && !path.ends_with(&['.']);
            let path: String = path.iter().collect();
            let is_descriptor = path.contains('/');
            let path = path.replace(['/', '$'], ".");
            let path = path.trim_matches('.');
            let parts = path.split('.').count();
            if parts > MOST_PARTS || path.len() > AstIndex::LONGEST_NAME {
                continue;
            }
            if parts == 1 {
                let is_added = i > 0 && text.tokens[i - 1].kind == Kind::Mark('+');
                if is_all && is_added && is_upper(path) {
                    found.push((token.start, format!("{STRING}{path}")));
                }
            } else if path.split('.').skip(1).any(is_upper) {
                found.push((token.start, format!("{STRING}{path}")));
                // Of `(ILa/Gate;)V` this has `ILa/Gate`.
                if is_descriptor && let Some(start) = path.find('L') {
                    found.push((token.start, format!("{STRING}{}", &path[start + 1..])));
                }
            }
        }
    }
    found
}

/// The methods that say whether something carries an annotation, or give it: those of the JDK,
/// JUnit, Spring and ArchUnit.
const ASKS_FOR_IT: [&str; 21] = [
    "areAnnotatedWith",
    "areNotAnnotatedWith",
    "beAnnotatedWith",
    "findAnnotatedFields",
    "findAnnotatedFieldValues",
    "findAnnotatedMethods",
    "findAnnotation",
    "findMergedAnnotation",
    "findRepeatableAnnotations",
    "getAnnotation",
    "getAnnotationsByType",
    "getDeclaredAnnotation",
    "getDeclaredAnnotationsByType",
    "getElementsAnnotatedWith",
    "getMergedAnnotation",
    "hasAnnotation",
    "isAnnotated",
    "isAnnotatedWith",
    "isAnnotationPresent",
    "isNotAnnotatedWith",
    "notBeAnnotatedWith",
];
/// How far back the name of such a method is looked for.
const LOOKED_BACK: usize = 300;

/// Where the class literal ends that begins with the type ending at `end`.
fn literal_end(text: &[char], end: usize, language: Language) -> Option<usize> {
    let past = |word: &str, from: usize| -> Option<usize> {
        let to = from + word.len();
        let is_there = text.get(from..to)?.iter().copied().eq(word.chars());
        let is_whole = text.get(to).is_none_or(|c| !in_name(*c));
        (is_there && is_whole).then_some(to)
    };
    match language {
        Language::Java => past(".class", end),
        Language::Kotlin => {
            let end = past("::class", end)?;
            Some(past(".java", end).unwrap_or(end))
        }
        Language::Scala => None,
    }
}

/// Whether a class says at `at` what it is called.
fn is_declared_at(text: &[char], at: usize) -> bool {
    let word = ['c', 'l', 'a', 's', 's'];
    let end = text[..at].iter().rposition(|c| !c.is_whitespace());
    let before = end.and_then(|end| text[..=end].strip_suffix(&word));
    before.is_some_and(|before| !before.last().is_some_and(|c| in_name(*c)))
}

/// Whether the class literal with the last part of its name at `at` is what `isAnnotated` and
/// the like look for. In `findAnnotation(Checked.class, ExtendWith.class)` it is the second,
/// and the first is what it is looked for on.
fn is_asked_for(text: &[char], at: usize, end: usize) -> bool {
    let is_blank = |c: &&char| c.is_whitespace();
    let is_in_path = |c: &&char| in_name(**c) || **c == '.';
    let path = text[..at].iter().rev().take_while(is_in_path).count();
    let blank = text[..at - path].iter().rev().take_while(is_blank);
    let before = at - path - blank.count();
    let after = text[end..].iter().find(|c| !c.is_whitespace());
    let open = match (text[..before].last(), after) {
        (Some('('), Some(')')) => Some(before - 1),
        (Some(','), Some(')' | ',')) => {
            let mut depth = 0;
            let first = before.saturating_sub(LOOKED_BACK);
            (first..before)
                .rev()
                .find(|i| {
                    match text[*i] {
                        ')' | ']' | '}' => depth += 1,
                        '(' | '[' | '{' if depth == 0 => return true,
                        '(' | '[' | '{' => depth -= 1,
                        _ => {}
                    }
                    false
                })
                .filter(|i| text[*i] == '(')
        }
        _ => None,
    };
    open.is_some_and(|open| {
        let name = text[..open].iter().rev().take_while(|c| in_name(**c));
        let name: String = text[open - name.count()..open].iter().collect();
        ASKS_FOR_IT.contains(&name.as_str())
    })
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
    pub(crate) fn of(
        text: &'a Text,
        units: &'a [Unit],
        imports: &'a [Import],
        reading: Reading,
    ) -> Self {
        let Reading {
            language,
            extends_inside,
            ..
        } = reading;
        // Whether a function can be declared outside a type, and then be called by nothing
        // but its name.
        let calls = language != Language::Java;
        let mut imported: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut everywhere = Vec::new();
        for import in imports {
            let has_type = || import.path.split('.').any(is_upper);
            match &import.name {
                Some(name) => imported.entry(name).or_default().push(&import.path),
                None if language == Language::Scala || has_type() => {
                    everywhere.push(format!("{IMPORT}{}", import.path));
                }
                None => {}
            }
        }
        let known: HashSet<&str> = units
            .iter()
            .flat_map(|unit| unit.names.iter().map(String::as_str))
            .chain(imported.keys().copied())
            .collect();
        let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        // The types, by the one that each is in.
        let mut inside: HashMap<(Option<usize>, &str), usize> = HashMap::new();
        let mut first: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, unit) in units.iter().enumerate() {
            for name in &unit.names {
                by_name.entry(name).or_default().push(i);
                if unit.key.is_some() {
                    inside.insert((unit.of, name), i);
                }
            }
            if let Some(of) = unit.of.filter(|_| unit.runs_first) {
                first.entry(of).or_default().push(i);
            }
        }
        let by_name = by_name.into_iter().map(|(name, all)| (name, all.into()));
        let by_name: HashMap<&str, Rc<[usize]>> = by_name.collect();

        let mut ids: HashMap<String, usize> = HashMap::new();
        let mut names = Vec::new();
        let mut named: Vec<Rc<[usize]>> = Vec::new();
        let mut found = Vec::new();
        let mut add = |at: usize, word: String, unit: Option<usize>| {
            let id = *ids.entry(word).or_insert_with_key(|word| {
                let last = word.rsplit('.').next().unwrap_or(word);
                let last = last.trim_start_matches([CARRIED, WHOLE, INHERITED, STRING]);
                // Which of many types it is comes out when the name is settled.
                let is_open = |all: &&Rc<[usize]>| !is_upper(last) || all.len() <= MOST_OF_A_NAME;
                let all = by_name.get(last).filter(is_open).cloned();
                named.push(unit.map_or(all.unwrap_or_default(), |unit| [unit].into()));
                names.push(word.clone());
                names.len() - 1
            });
            found.push((at, id));
        };
        let declares: HashSet<usize> = units.iter().filter_map(|unit| unit.named_at).collect();
        // The types that the word is in, from the outside in.
        let mut around: Vec<usize> = Vec::new();
        let mut types = (0..units.len())
            .filter(|i| units[*i].body.is_some())
            .peekable();
        let mut chain: Option<Chain> = None;
        // What `java.util.@Nullable List` goes on with after the annotation.
        let mut before_annotation: Option<Chain> = None;
        for (at, word) in words(&text.code) {
            let end = at + word.len();
            while let Some(next) = types.next_if(|i| units[*i].span.0 <= at) {
                around.push(next);
            }
            around.retain(|i| units[*i].span.1 > at);
            if declares.contains(&at) {
                (chain, before_annotation) = (None, None);
                continue;
            }
            let next = text.code[end..].iter().find(|c| **c != ' ');
            let is_called = text.code[..at].ends_with(&[':', ':'])
                || matches!(next, Some('('))
                || (calls && matches!(next, Some('{' | '<')));
            let word: String = word.iter().collect();

            // Whether it goes on from the names before it, or from something else.
            let mark = |to: usize| {
                let i = text.code[..to].iter().rposition(|c| !c.is_whitespace());
                i.map(|i| (i, text.code[i]))
            };
            let is_annotation = matches!(mark(at), Some((_, '@')));
            let dot = |to: usize| match mark(to) {
                Some((dot, '.')) if dot == 0 || text.code[dot - 1] != '.' => Some(dot),
                _ => None,
            };
            let ends_at = |dot: usize| mark(dot).map_or(0, |(i, _)| i + 1);
            let mut goes_on = dot(at).is_some();
            let is_next = |chain: &Chain| dot(at).is_some_and(|dot| ends_at(dot) == chain.end);
            let mut last = chain.take().filter(|last| {
                if is_annotation
                    && let Some((sign, _)) = mark(at)
                    && dot(sign).is_some_and(|dot| ends_at(dot) == last.end)
                {
                    return true;
                }
                is_next(last) || (last.text == "new" && last.parts > 1)
            });
            if is_annotation {
                before_annotation = last.take();
            } else if last.is_none() && !goes_on {
                last = before_annotation.take();
            }
            goes_on |= last.is_some();
            if last.as_ref().is_some_and(|last| last.text == "new") {
                last = None;
            }

            let is_type = is_upper(&word);
            if !is_type {
                if is_called || text.code[..at].ends_with(&['.']) {
                    add(at, format!("{word}{CALLED}"), None);
                }
                if known.contains(word.as_str()) || (calls && is_called) {
                    add(at, word.clone(), None);
                }
            }
            let mut now = Chain {
                end,
                text: String::new(),
                parts: 1,
                key: None,
                unit: None,
                can_be_inherited: false,
                is_over: false,
                is_carried: is_annotation || last.as_ref().is_some_and(|last| last.is_carried),
            };
            // Who only names an annotation has nothing of what that carries itself. Java
            // shows by an `@` who does carry it, and elsewhere that is not looked at. Of a
            // class that is handed on anything can be read.
            let is_carried = is_type
                && match literal_end(&text.code, end, language) {
                    Some(end) => !is_asked_for(&text.code, at, end),
                    None if language == Language::Java => now.is_carried,
                    None => !is_declared_at(&text.code, at),
                };
            let mut add = |at: usize, word: String, unit: Option<usize>| match is_carried {
                true => add(at, format!("{CARRIED}{word}"), unit),
                false => add(at, word, unit),
            };
            if !goes_on {
                now.text = word;
                if !is_type {
                    chain = Some(now);
                    continue;
                }
                let word = &now.text;
                now.can_be_inherited = extends_inside;
                let mut of = around.iter().rev().map(|i| Some(*i)).chain([None]);
                let unit = of.find_map(|of| {
                    let unit = inside.get(&(of, word.as_str())).copied();
                    now.can_be_inherited |= unit.is_none() && of.is_some_and(|i| units[i].extends);
                    Some((unit?, of))
                });
                now.unit = unit.map(|(unit, _)| unit);
                now.key = now.unit.and_then(|unit| units[unit].key.clone());
                // What a type declares has no name yet where the type begins, but in a
                // record.
                let is_in_header = unit.is_some_and(|(_, of)| {
                    of.is_some_and(|of| units[of].body.is_some_and(|body| at < body))
                });
                if let Some(key) = &now.key {
                    add(at, format!("{WHOLE}{key}"), now.unit);
                }
                if now.can_be_inherited && (now.key.is_some() || imported.contains_key(&**word)) {
                    add(at, format!("{INHERITED}{word}"), None);
                }
                if now.key.is_none() || is_in_header {
                    add(at, word.clone(), None);
                }
                chain = Some(now);
                continue;
            }
            // `gate.new Key()` in Java.
            if word == "new" {
                (now.text, now.parts) = (word, 2);
                chain = Some(now);
                continue;
            }
            let whole = last.filter(|last| {
                let is_long = last.parts == MOST_PARTS
                    || last.text.len() + word.len() >= AstIndex::LONGEST_NAME;
                !last.text.is_empty() && !is_long
            });
            let Some(last) = whole else {
                if is_type {
                    add(at, format!("{MEMBER}{word}"), None);
                }
                chain = Some(now);
                continue;
            };
            let was_type = last.key.is_some() || last.text.split('.').any(is_upper);
            if !is_type && was_type {
                // Whatever that is, it is a value.
                chain = Some(now);
                continue;
            }
            now.text = format!("{}.{word}", last.text);
            now.parts = last.parts + 1;
            now.can_be_inherited = last.can_be_inherited;
            now.is_over = last.is_over;
            if let Some(key) = last.key {
                now.unit = last
                    .unit
                    .and_then(|of| inside.get(&(Some(of), word.as_str())).copied());
                // A type that extends nothing has only what is in the file.
                now.is_over |= now.unit.is_none() && last.unit.is_some_and(|of| !units[of].extends);
                let key = format!("{key}.{word}");
                if !now.is_over {
                    add(at, format!("{WHOLE}{key}"), now.unit);
                }
                if now.can_be_inherited {
                    add(at, format!("{INHERITED}{}", now.text), None);
                }
                now.key = Some(key);
            } else if is_type || (calls && is_called) {
                // The path of a type, or in Kotlin and Scala of a function.
                add(at, now.text.clone(), None);
            }
            chain = Some(now);
        }
        for (at, name) in named_in_strings(text) {
            add(at, name, None);
        }
        found.sort_by_key(|(at, _)| *at);

        let carry = units.iter().filter(|unit| unit.is_annotation);
        let carry: Vec<(usize, usize)> = carry.map(|unit| (unit.span.0, unit.declared)).collect();
        let is_brought = |(at, _): &(usize, usize)| {
            let next = carry.partition_point(|(from, _)| from <= at);
            next > 0 && *at < carry[next - 1].1
        };
        let brought: Vec<bool> = found.iter().map(is_brought).collect();
        let (mut only_brought, mut others) = (HashSet::new(), HashSet::new());
        if !carry.is_empty() {
            for ((_, id), is_brought) in found.iter().zip(&brought) {
                let name = names[*id].trim_start_matches([CARRIED, INHERITED]);
                match is_brought {
                    true => only_brought.insert(head_of(name).0.to_string()),
                    false => others.insert(head_of(name).0.to_string()),
                };
            }
            only_brought.retain(|name| !others.contains(name));
        }

        Self {
            brought,
            only_brought,
            steps: MOST_STEPS,
            names_left: MOST_NAMES,
            was_cut: false,
            found: Marked::up_to(names.len()),
            seen: Marked::up_to(units.len()),
            units,
            words: found,
            names,
            named,
            by_name,
            first,
            imported,
            everywhere,
            imports,
            language,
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
            for at in self.between(one.span).filter(|at| !self.brought[*at]) {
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
        let mut brought = BTreeSet::new();
        if one.is_annotation {
            self.found.clear();
            for at in self.between((one.span.0, one.declared)) {
                self.found.insert(self.words[at].1);
            }
            brought = self.meant_by_found();
            brought.retain(|name| !name.ends_with(CALLED));
        }
        let mut keys: Vec<String> = Vec::new();
        let mut around = one.of.filter(|_| !is_type);
        while let Some(i) = around {
            let key = self.units[i].key.iter();
            keys.extend(key.map(|key| format!("{WHOLE}{key}")));
            around = self.units[i].of;
        }
        // Each has those further out in it, so what they take is counted and not how many.
        let further: usize = keys.iter().skip(1).map(String::len).sum();
        if !self.may_name(further / A_NAME) {
            keys.truncate(1);
        }
        deps.extend(keys);
        let imports = if is_type { self.imports.len() } else { 0 };
        if self.may_name(self.everywhere.len() + imports) {
            deps.extend(self.everywhere.iter().cloned());
            let imports = self.imports[..imports].iter();
            let imports = imports.filter(|import| {
                let name = import.name.as_deref();
                name.is_none_or(|name| !self.only_brought.contains(name))
            });
            deps.extend(imports.map(|import| format!("{IMPORT}{}", import.path)));
        }
        deps.extend(brought.into_iter().map(|name| format!("{BROUGHT}{name}")));
        deps.into_iter().collect()
    }

    /// Everything that the file mentions.
    pub(crate) fn all(&self) -> Vec<String> {
        let all: Vec<usize> = (0..self.names.len()).collect();
        let mut deps = self.meant(&all);
        let imports = self.imports.iter();
        deps.extend(imports.map(|import| format!("{IMPORT}{}", import.path)));
        deps.into_iter().collect()
    }

    /// What the names that were found stand for, or only the names when that would be
    /// too many: a hundred imports can end in one name.
    fn meant_by_found(&mut self) -> BTreeSet<String> {
        let names = self.found.all.iter().map(|id| self.names[*id].as_str());
        let names = names.map(|name| name.trim_start_matches(CARRIED));
        let means = names.filter_map(|name| self.imported.get(head_of(name).0));
        let count = means.map(Vec::len).sum();
        if self.may_name(count) {
            return self.meant(&self.found.all);
        }
        let names = self.found.all.iter().map(|id| self.names[*id].clone());
        names.collect()
    }

    /// What the names stand for in this file: with the path of what is imported. That is
    /// looked up again when all files are read, and it is here so that a declaration is
    /// not the same when an import gives its names to something else.
    fn meant(&self, names: &[usize]) -> BTreeSet<String> {
        let mut deps = BTreeSet::new();
        for id in names {
            let whole = &self.names[*id];
            let (carried, name) = match whole.strip_prefix(CARRIED) {
                Some(name) => (CARRIED.to_string(), name),
                None => (String::new(), whole.as_str()),
            };
            let (head, rest) = head_of(name);
            let paths = self.imported.get(head).filter(|_| !head.is_empty());
            let mark = match self.language {
                _ if rest.is_empty() => String::from(IMPORT),
                // That can start from any package around.
                Language::Scala => String::new(),
                _ => String::from(WHOLE),
            };
            for path in paths.into_iter().flatten() {
                deps.insert(format!("{carried}{mark}{path}{rest}"));
            }
            // In Scala an import can be for one method only.
            if paths.is_none() || self.language == Language::Scala {
                deps.insert(whole.clone());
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
            ranges.push((of.starts(), of.body.unwrap_or(of.span.1)));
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
                    let named = self.named[id].clone();
                    if !named.is_empty() && self.step(named.len()) {
                        waiting.extend(named.iter());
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
                let next = &self.units[next];
                ranges.push((next.starts(), next.span.1));
            }
        }
    }

    /// The units that the annotations of a test name in a string, as
    /// `@MethodSource("cases")` does, and those with the name of the test itself, which
    /// is where the cases come from when no string says so. No other test gives any.
    fn named_in_annotations(&self, test: &Unit) -> Vec<usize> {
        let raw = &self.text.raw[test.span.0..test.declared.max(test.span.0)];
        // A name that many units have says little, and there can be many tests.
        let called = |word: &str| {
            let units = self.by_name.get(word).cloned().unwrap_or_default();
            units.iter().copied().take(MOST_OF_A_NAME).collect()
        };
        let words = words(raw).map(|(_, word)| word.iter().collect::<String>());
        let mut found: Vec<usize> = words
            .flat_map(|word| -> Vec<usize> { called(&word) })
            .collect();
        for name in &test.names {
            let mut same: Vec<usize> = called(name);
            same.retain(|unit| !self.units[*unit].is_test);
            found.extend(same);
        }
        found
    }
}

/// What the declarations of a whole tree say about a name.
pub(crate) struct Tree<'t, 'a> {
    nodes: &'a HashMap<String, AstNode>,
    types: &'t Types<'a>,
    above: &'t Above<'a>,
    /// What the methods and fields of a type give, by type and name.
    gives: HashMap<&'a str, BTreeMap<&'a str, Vec<&'t [&'a str]>>>,
    brings: Brings<'a>,
}

/// How much is looked at for what the calls of one declaration give, and how many types
/// that can be. Of the 77,000 declarations in the JDK's compiler and one other project
/// none took a tenth of the first or was given more than 195.
///
/// It is for each on its own. What is left of a limit for all of them would depend on
/// which was first, and that on the threads.
const LOOKUPS: usize = 50_000;
const MOST_GIVEN: usize = 1_000;

impl<'t, 'a> Tree<'t, 'a> {
    pub(crate) fn of(
        nodes: &'a HashMap<String, AstNode>,
        types: &'t Types<'a>,
        above: &'t Above<'a>,
        gives: impl Iterator<Item = &'t (&'a str, &'a Given, Vec<&'a str>)>,
        brings: Brings<'a>,
    ) -> Self
    where
        'a: 't,
    {
        let mut by_type: HashMap<&str, BTreeMap<&str, Vec<&[&str]>>> = HashMap::new();
        for (of, given, types) in gives.filter(|(_, _, types)| !types.is_empty()) {
            let of = by_type.entry(of).or_default();
            for name in &given.names {
                of.entry(name).or_default().push(types);
            }
        }
        Self {
            nodes,
            types,
            above,
            gives: by_type,
            brings,
        }
    }

    /// The types that are a test by their name and only hold tests, each of which is
    /// in the index. They would stand for all of them.
    ///
    /// One that extends a type with tests in it runs those too, under its own name, and
    /// nothing else in the index says so.
    pub(crate) fn only_hold_tests(&self) -> Vec<String> {
        let mut with_tests: HashSet<&str> = HashSet::new();
        let mut hold: HashSet<&str> = HashSet::new();
        for (key, node) in self.nodes {
            if let Some((owner, _)) = key.split_once("::")
                && node.kind == "test"
                && self.types.keys.contains(owner)
                && with_tests.insert(owner)
            {
                // A type around it holds them as well.
                let mut around = Some(owner);
                while let Some(of) = around.filter(|of| hold.insert(of)) {
                    around = of.rsplit_once('.').map(|(up, _)| up);
                }
            }
        }
        let inherits = |key: &'a str| {
            let mut all = with_above([key], self.above);
            all.remove(key);
            all.iter().any(|up| with_tests.contains(up))
        };
        let types = self.nodes.iter();
        types
            .filter(|(key, node)| node.kind == "test" && hold.contains(key.as_str()))
            .filter(|(key, _)| !inherits(key))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// What a Java, Kotlin or Scala declaration depends on, of what `uses` says: what
    /// some file here declares, and for a type what its file imports as well. `meaning` is
    /// what those names are in each file that has the declaration.
    ///
    /// And whether that is all. When its calls give too much, the caller has to add
    /// `all_given`.
    pub(crate) fn known_names(
        &self,
        key: &str,
        uses: &[String],
        meaning: &[&HashMap<&str, Vec<&'a str>>],
    ) -> (Vec<String>, bool) {
        let is_type = !key.contains("::");
        let mut kept: Vec<String> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::from([key]);
        // What an annotation carries is for those who carry it, unless that was too much.
        let is_brought = |name: &str| name.starts_with(BROUGHT) && self.brings.contains_key(key);
        // Whoever has an annotation can ask what that carries.
        let asks = uses.iter().any(|name| name == ITS_ANNOTATION);
        let mut brought: Vec<&str> = Vec::new();
        // The types that something here can be called on.
        let mut types: Vec<&str> = Vec::new();
        let mut calls: BTreeSet<&str> = BTreeSet::new();
        for name in uses {
            if let Some(name) = name.strip_suffix(CALLED) {
                calls.insert(name);
                continue;
            }
            if name.ends_with("::") && seen.insert(name) {
                kept.push(name.clone());
            }
            let meant = meaning
                .iter()
                .filter_map(|of_file| of_file.get(name.as_str()));
            let mut is_here = false;
            for one in meant.flatten() {
                is_here = true;
                if is_brought(name) {
                    continue;
                }
                if *one != key && (asks || is_carried(name)) {
                    brought.extend(self.brings.get(one).into_iter().flatten());
                }
                if !name.starts_with(STRING) {
                    types.push(one.split_once("::").map_or(one, |(of, _)| of));
                }
                if seen.insert(one) {
                    kept.push(one.to_string());
                }
            }
            let path = name.trim_start_matches([BROUGHT, CARRIED]);
            if let Some(path) = path.strip_prefix(IMPORT)
                && is_type
                && !is_here
                && seen.insert(path)
            {
                kept.push(path.to_string());
            }
        }
        let given = self.given_by(&calls, types);
        for name in brought.iter().chain(given.iter().flatten()) {
            if seen.insert(name) {
                kept.push(name.to_string());
            }
        }
        (kept, given.is_some())
    }

    /// Every type that a call of anything gives.
    pub(crate) fn all_given(&self) -> BTreeSet<&'a str> {
        // Each only once, however many names it goes by.
        let mut had: HashSet<*const &str> = HashSet::new();
        let members = self.gives.values().flat_map(BTreeMap::values).flatten();
        let members = members.filter(|types| had.insert(types.as_ptr()));
        members.flat_map(|types| types.iter()).copied().collect()
    }

    /// The types that the calls give, when each is made on any of `types` or on what
    /// another one gave. `door.check().verdict` mentions neither the report that is
    /// checked nor its verdict, and depends on both.
    ///
    /// Nothing when that is too much to look at or to keep.
    fn given_by(&self, calls: &BTreeSet<&str>, mut types: Vec<&'a str>) -> Option<Vec<&'a str>> {
        if calls.is_empty() {
            return Some(Vec::new());
        }
        let mut seen: HashSet<&str> = types.iter().copied().collect();
        let mut given: Vec<&str> = Vec::new();
        let mut is_given: HashSet<&str> = HashSet::new();
        // Each only once, however many of its names are called.
        let mut had: HashSet<*const &str> = HashSet::new();
        let mut left = LOOKUPS;
        while let Some(of) = types.pop() {
            let mut above = self.above.get(of).map_or(&[][..], Vec::as_slice);
            let members = self.gives.get(of);
            if members.is_none() && above.is_empty() && !self.types.keys.contains(of) {
                // A last name, that stands for all that have it.
                above = self.types.named(of);
            }
            let count = members.map_or(0, |members| members.len().min(calls.len()));
            left = left.checked_sub(1 + above.len() + count)?;
            // It can be declared by any type above.
            for up in above {
                if seen.insert(up) {
                    types.push(up);
                }
            }
            let Some(members) = members else {
                continue;
            };
            let called: Vec<&Vec<&[&str]>> = if calls.len() < members.len() {
                calls.iter().filter_map(|call| members.get(call)).collect()
            } else {
                let called = members.iter().filter(|(name, _)| calls.contains(*name));
                called.map(|(_, given)| given).collect()
            };
            for one in called.into_iter().flatten() {
                left = left.checked_sub(1)?;
                if !had.insert(one.as_ptr()) {
                    continue;
                }
                left = left.checked_sub(one.len())?;
                for gives in one.iter() {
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
