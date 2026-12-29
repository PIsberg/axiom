//! What a Java, Kotlin or Scala file declares.
//!
//! The parser used to go line by line and wanted an annotation, a modifier and a
//! brace where the commonest style has them. A parameterized test whose table
//! takes several lines, a package-private method, a Kotlin test with a sentence for
//! a name and every method of a class with its brace on the next line were not in
//! the index, and nothing said so. This one reads tokens with their brackets
//! matched, only where a declaration can be: in a file and in a type. The body of a
//! method is passed over, so what an anonymous class in it overrides is no method of
//! the class around it.

use crate::AstIndex;
use crate::extents::{Extent, Owner};
use crate::jvm_names::{File, Language, MEMBER};
use crate::jvm_uses::{Given, Import, Reading, Unit, Uses};
use crate::tokens::{DEEPEST, Kind, Strings, Text};
use std::collections::{BTreeSet, HashSet};

const MODIFIERS: [&str; 44] = [
    "public",
    "private",
    "protected",
    "internal",
    "static",
    "final",
    "abstract",
    "sealed",
    "open",
    "native",
    "synchronized",
    "transient",
    "volatile",
    "strictfp",
    "default",
    "non",
    "data",
    "inner",
    "inline",
    "value",
    "annotation",
    "companion",
    "override",
    "suspend",
    "operator",
    "infix",
    "tailrec",
    "external",
    "const",
    "lateinit",
    "actual",
    "expect",
    "vararg",
    "noinline",
    "crossinline",
    "reified",
    "implicit",
    "lazy",
    "case",
    "transparent",
    "opaque",
    "enum",
    "package",
    "extension",
];

/// What frameworks take to mean that a class is made and given its parts by them.
const MANAGED: [&str; 7] = [
    "Component",
    "Service",
    "Repository",
    "Controller",
    "RestController",
    "Configuration",
    "Bean",
];

const INJECTED: [&str; 3] = ["Inject", "Autowired", "Resource"];

/// The type or the file that declarations are read inside of.
#[derive(Clone)]
struct Around {
    name: String,
    /// The same with the types around it, as its key has it. Nothing when that would be
    /// longer than a key can be.
    path: String,
    /// Whether that is a type. Java has no method outside one.
    is_type: bool,
    is_managed: bool,
    /// Whether every brace it is in has another one. If not, one is missing
    /// somewhere, and where anything in it ends is a guess.
    is_closed: bool,
    /// Where it is in the units, for a type.
    unit: Option<usize>,
}

struct Declared {
    /// Where it is in the units.
    unit: usize,
    /// The path of the type that it is or is in.
    of: String,
    /// Nothing for a type.
    member: Option<String>,
    is_test: bool,
    /// Lines counted from zero: of the declaration below its annotations, and of
    /// the whole.
    first: usize,
    header: usize,
    last: usize,
    /// Where it is in the text, annotations included.
    span: (usize, usize),
    is_closed: bool,
    signature: String,
    bases: Vec<String>,
}

/// Where the parts of a declaration are, as tokens.
struct Parts {
    /// The first of its annotations.
    start: usize,
    /// The first after them.
    declared: usize,
    /// The brace, the `=` or whatever else ends its header.
    header: usize,
    /// The token after it.
    end: usize,
    /// Whether that was found. A brace without another one ends with the file, and
    /// nothing may be written over the rest of a file on that ground.
    is_closed: bool,
}

struct Reader<'a> {
    text: &'a Text,
    language: Language,
    in_test_file: bool,
    /// How far each line is indented.
    indents: Vec<usize>,
    package: String,
    imports: Vec<Import>,
    has_module: bool,
    declared: Vec<Declared>,
    /// All that a declaration in the file can use by a name, or that runs for it.
    units: Vec<Unit>,
    /// A type, and what methods or fields in it give to who calls or reads them.
    gives: Vec<(String, Given)>,
    /// A type, and what is given to it by a framework.
    injected: Vec<(String, String)>,
    /// What is extended in the body of a method or in the value of a field.
    local: BTreeSet<String>,
    depth: usize,
}

fn is_test_annotation(name: &str, in_test_file: bool) -> bool {
    (name.ends_with("Test") && !name.starts_with("Before") && !name.starts_with("After"))
        || matches!(name, "TestFactory" | "TestTemplate" | "Theory")
        || (in_test_file && matches!(name, "Property" | "Example"))
}

fn is_upper(word: &str) -> bool {
    word.starts_with(char::is_uppercase)
}

/// The path of a type called `name` in what is around it.
fn path_in(around: &Around, name: &str) -> String {
    let path = match (around.is_type, around.path.as_str()) {
        (false, _) => name.to_string(),
        (true, "") => return String::new(),
        (true, path) => format!("{path}.{name}"),
    };
    match path.len() <= AstIndex::LONGEST_KEY {
        true => path,
        false => String::new(),
    }
}

impl Reader<'_> {
    fn is_named(&self, i: usize, words: &[&str]) -> bool {
        self.text
            .word(i)
            .is_some_and(|word| words.contains(&word.as_str()))
    }

    /// The name at token `i`. Kotlin and Scala take any text between backticks.
    fn name(&self, i: usize) -> Option<String> {
        self.text
            .name(i)
            .filter(|name| {
                let has_dollar = || name.contains('$') && name.len() <= AstIndex::LONGEST_NAME;
                AstIndex::is_valid_identifier(name) || has_dollar()
            })
            .or_else(|| self.in_backticks(i))
    }

    fn in_backticks(&self, i: usize) -> Option<String> {
        let token = self.text.tokens.get(i)?;
        let raw = &self.text.raw[token.start..token.end];
        let inside = raw.strip_prefix(&['`'])?.strip_suffix(&['`'])?;
        let title = AstIndex::title_in_key(&inside.iter().collect::<String>());
        (!title.is_empty()).then_some(title)
    }

    /// The token after the bracket at `i`, or `to` for one that does not close.
    fn past(&self, i: usize, to: usize) -> usize {
        self.text.past(i).unwrap_or(to).min(to)
    }

    fn past_angle(&self, i: usize) -> usize {
        self.text.past_angle(i).unwrap_or(i + 1)
    }

    /// The token after the annotation at `i`, and the last part of its name.
    fn annotation(&self, i: usize, to: usize) -> (usize, String) {
        let mut at = i + 1;
        // Kotlin says what of a property one is for: `@get:Rule`, `@file:[A B]`.
        if self.language == Language::Kotlin && self.text.is(at + 1, ':') {
            at += 2;
            if self.text.is(at, '[') {
                return (self.past(at, to), String::new());
            }
        }
        let mut name = self.text.name(at).unwrap_or_default();
        while self.text.is(at + 1, '.')
            && let Some(part) = self.text.name(at + 2)
        {
            name = part;
            at += 2;
        }
        at += 1;
        if self.text.is(at, '<') {
            at = self.past_angle(at);
        }
        if self.text.is(at, '(') && !self.text.is_fresh(at) {
            at = self.past(at, to);
        }
        (at.min(to), name)
    }

    fn walk(&mut self, from: usize, to: usize, around: &Around) {
        if self.depth == DEEPEST {
            return;
        }
        self.depth += 1;
        let mut at = from;
        while at < to {
            let next = match self.language {
                Language::Java => self.java(at, to, around),
                _ => self.kotlin_or_scala(at, to, around),
            };
            at = next.max(at + 1);
        }
        self.depth -= 1;
    }

    /// Read what starts at `start`, up to its semicolon or through its braces, and
    /// give the token after it.
    fn java(&mut self, start: usize, to: usize, around: &Around) -> usize {
        let text = self.text;
        let mut annotations: Vec<String> = Vec::new();
        // What is in no brackets, and where the first annotation is not.
        let mut head: Vec<usize> = Vec::new();
        // The names after the first in `int a = 1, b = 2;`.
        let mut more: Vec<String> = Vec::new();
        let (mut is_value, mut has_list) = (false, false);
        let mut at = start;
        while at < to {
            match text.kind(at) {
                Some(Kind::Mark('@')) if !text.is_word(at + 1, "interface") => {
                    let (past, name) = self.annotation(at, to);
                    annotations.push(name);
                    at = past;
                    continue;
                }
                Some(Kind::Mark(mark @ ('(' | '['))) => {
                    has_list |= mark == '(';
                    head.push(at);
                    at = self.past(at, to);
                    continue;
                }
                Some(Kind::Mark('<')) if !is_value => {
                    at = self.past_angle(at);
                    continue;
                }
                Some(Kind::Mark('{')) if is_value => {
                    at = self.past(at, to);
                    continue;
                }
                Some(Kind::Mark(';' | '{' | '}')) => break,
                Some(Kind::Mark('=')) => is_value = true,
                // `int size() default 1;` in an annotation.
                Some(Kind::Word) if has_list && text.is_word(at, "default") => is_value = true,
                Some(Kind::Word) if is_value && text.is(at - 1, ',') => more.extend(self.name(at)),
                _ => {}
            }
            if !is_value || text.is(at, '=') {
                head.push(at);
            }
            at += 1;
        }

        let has_body = at < to && text.is(at, '{');
        let end = if has_body { self.past(at, to) } else { at + 1 };
        let declared = head.first().copied();
        let parts = Parts {
            start,
            declared: declared.unwrap_or(start),
            header: at,
            end: end.min(to),
            is_closed: !has_body || text.past(at).is_some(),
        };
        let Some(declared) = declared else {
            if has_body {
                self.add_unit(around, Vec::new(), &parts, true, false);
            }
            return end;
        };
        if text.is_word(declared, "package") {
            self.add_package(declared + 1, at);
            return end;
        }
        if text.is_word(declared, "import") {
            // Which types `import module java.sql;` brings is written in no file here.
            if text.is_word(declared + 1, "module") && text.word(declared + 2).is_some() {
                self.has_module = true;
                return end;
            }
            let first = declared + 1 + usize::from(text.is_word(declared + 1, "static"));
            self.import(first, at);
            return end;
        }

        let first_open = head.iter().position(|i| text.is(*i, '('));
        let before = &head[..first_open.unwrap_or(head.len())];
        let keyword = before.iter().position(|&i| {
            self.is_named(i, &["class", "interface", "enum"])
                || (text.is_word(i, "record") && self.name(i + 1).is_some())
        });
        if let Some(keyword) = keyword.filter(|_| has_body)
            && let Some(name) = self.name(head[keyword] + 1)
        {
            let bases = self.bases(&head[keyword + 1..]);
            let unit = self.units.len();
            let inside = Around {
                is_type: true,
                is_managed: annotations.iter().any(|a| MANAGED.contains(&a.as_str())),
                is_closed: around.is_closed && parts.is_closed,
                unit: Some(unit),
                path: path_in(around, &name),
                name,
            };
            let is_abstract = before
                .iter()
                .any(|&i| self.is_named(i, &["abstract", "interface"]));
            self.declare_type(around, &inside, &parts, bases, is_abstract);
            self.units[unit].is_annotation = keyword.checked_sub(1).is_some_and(|sign| {
                text.is(head[sign], '@') && text.is_word(head[keyword], "interface")
            });
            // What a record holds is read by its name.
            if text.is_word(head[keyword], "record")
                && let Some(open) = first_open
            {
                self.give_parameters(&inside, head[open]);
            }
            self.walk(at + 1, end.saturating_sub(1), &inside);
            return end;
        }

        let is_injected = annotations.iter().any(|a| INJECTED.contains(&a.as_str()));
        let assigned = head.iter().position(|i| text.is(*i, '='));
        let Some(open) = first_open.filter(|open| assigned.is_none_or(|at| at > *open)) else {
            let named = &head[..assigned.unwrap_or(head.len())];
            if is_injected {
                self.inject(around, named);
            }
            // A field, or a block and what else has a body and no parameters.
            let ends_name = |i: usize| i + 1 == named.len() || text.is(named[i + 1], ',');
            let mut names = more;
            if !has_body {
                names.extend(
                    (0..named.len())
                        .filter(|i| ends_name(*i))
                        .filter_map(|i| self.name(named[i])),
                );
            }
            if let Some(first) = (0..named.len()).find(|i| ends_name(*i)) {
                self.give(around, &names, declared, named[first]);
            }
            let runs_first = has_body || is_value || !annotations.is_empty();
            self.add_unit(around, names, &parts, runs_first, false);
            return end;
        };
        // What an enum lists, `LOW(1), HIGH(2) {`, has no type in front of it.
        let returns = (open > 1 && !head[..open].iter().any(|i| text.is(*i, ',')))
            .then(|| {
                let mut before = head[..open - 1].iter().copied();
                before.rfind(|&i| !self.is_named(i, &MODIFIERS))
            })
            .flatten();
        let name = open.checked_sub(1).and_then(|i| self.name(head[i]));
        let is_constructor = returns.is_none() && has_body && name.as_ref() == Some(&around.name);
        let Some(name) = name.filter(|_| around.is_type && (returns.is_some() || is_constructor))
        else {
            // The constants of an enum.
            self.add_unit(around, Vec::new(), &parts, true, false);
            return end;
        };
        if is_injected || (is_constructor && around.is_managed) {
            self.inject_parameters(around, head[open]);
        }
        let is_test = self.is_test(&annotations, &name);
        // `<T extends Gate> void add(T it)` returns nothing.
        if returns.is_some_and(|i| text.word(i).is_none_or(|word| is_upper(&word))) {
            self.give(
                around,
                std::slice::from_ref(&name),
                declared,
                head[open - 1],
            );
        }
        let runs_first = is_constructor || self.is_set_up(&annotations, &name);
        let name = (name, head[open - 1]);
        self.declare_member(around, name, &parts, is_test, runs_first);
        end
    }

    /// Whether a method is run for each test beside it, or can be: what overrides a
    /// method is called by the class that has it.
    fn is_set_up(&self, annotations: &[String], name: &str) -> bool {
        annotations
            .iter()
            .any(|a| a.starts_with("Before") || a.starts_with("After") || a == "Override")
            || (self.in_test_file
                && [
                    "setUp",
                    "setup",
                    "tearDown",
                    "teardown",
                    "beforeAll",
                    "beforeEach",
                    "afterEach",
                    "afterAll",
                ]
                .iter()
                .any(|start| name.starts_with(start)))
    }

    /// Add a method, a field or a block.
    fn add_unit(
        &mut self,
        around: &Around,
        names: Vec<String>,
        parts: &Parts,
        runs_first: bool,
        is_test: bool,
    ) -> usize {
        self.extended_inside(parts.start, parts.end.min(self.text.tokens.len()));
        self.push_unit(around, names, parts, runs_first, is_test)
    }

    fn push_unit(
        &mut self,
        around: &Around,
        names: Vec<String>,
        parts: &Parts,
        runs_first: bool,
        is_test: bool,
    ) -> usize {
        let tokens = &self.text.tokens;
        let end = parts.end.max(parts.declared + 1).min(tokens.len());
        self.units.push(Unit {
            names,
            of: around.unit,
            runs_first,
            is_test,
            span: (tokens[parts.start].start, tokens[end - 1].end),
            declared: tokens[parts.declared].start,
            ..Unit::default()
        });
        self.units.len() - 1
    }

    /// The name of a type that starts at token `i`, with those that are in front of it as
    /// they are written, and the token after all of it. Nothing for a value.
    fn type_at(&self, i: usize, to: usize) -> (Option<String>, usize) {
        let text = self.text;
        let Some(first) = text.name(i) else {
            return (None, i + 1);
        };
        let mut path = first;
        let mut typed = is_upper(&path).then_some(path.len());
        let mut at = i + 1;
        while at + 1 < to
            && text.is(at, '.')
            && let Some(next) = text.name(at + 1)
            && path.len() + next.len() < AstIndex::LONGEST_NAME
        {
            path.push('.');
            path.push_str(&next);
            typed = is_upper(&next).then_some(path.len()).or(typed);
            at += 2;
        }
        let Some(typed) = typed else {
            return (None, at);
        };
        path.truncate(typed);
        // Of what is in front of the dot nothing is known.
        if i > 0 && text.is(i - 1, '.') {
            let last = path.rsplit('.').next().unwrap_or(&path);
            path = format!("{MEMBER}{last}");
        }
        (Some(path), at)
    }

    /// Record what is extended from token `from` up to `to` by a class without a name, or
    /// by one that is declared in a method. What those inherit has a name in them.
    fn extended_inside(&mut self, from: usize, to: usize) {
        let text = self.text;
        let is_kotlin = self.language == Language::Kotlin;
        let past_arguments = |mut at: usize| {
            while at < to {
                at = match text.kind(at) {
                    Some(Kind::Mark('<')) => self.past_angle(at),
                    Some(Kind::Mark('(' | '[')) => self.past(at, to),
                    _ => break,
                }
            }
            at
        };
        let mut found = BTreeSet::new();
        // Where one of them starts. `extends extends, extends, ..` is a list from each on.
        let mut read = HashSet::new();
        for i in from..to {
            let mut at = i + 1;
            let is_list = if text.is_word(i, "new") && !is_kotlin {
                let (_, past) = self.type_at(at, to);
                if !text.is(past_arguments(past), '{')
                    && !text.is_word(past_arguments(past), "with")
                {
                    continue;
                }
                false
            } else if is_kotlin && self.is_named(i, &["object", "class", "interface"]) {
                if text.word(at).is_some() {
                    at += 1;
                }
                at = past_arguments(at);
                if !text.is(at, ':') {
                    continue;
                }
                at += 1;
                true
            } else if !is_kotlin && self.is_named(i, &["extends", "implements", "with"]) {
                true
            } else {
                continue;
            };
            while at < to && read.insert(at) {
                let (name, past) = self.type_at(at, to);
                found.extend(name);
                at = past_arguments(past);
                if !is_list || !text.is(at, ',') {
                    break;
                }
                at += 1;
            }
        }
        self.local.extend(found);
    }

    /// Scala has an import wherever a statement can be.
    fn all_imports(&mut self) {
        let text = self.text;
        for i in 0..text.tokens.len() {
            let starts =
                || text.is_fresh(i) || i == 0 || text.is(i - 1, '{') || text.is(i - 1, ';');
            if text.is_word(i, "import") && starts() {
                let indent = self.indents.get(text.line(i)).copied().unwrap_or(0);
                let end = self.end_of_statement(i + 1, text.tokens.len(), indent);
                self.import(i + 1, end);
            }
        }
    }

    /// Record the package that is named from token `from` up to `to`. A Scala file can
    /// have several, one in the other.
    fn add_package(&mut self, from: usize, to: usize) {
        let named = self.dotted(from, to);
        let whole = match self.package.as_str() {
            "" => named,
            package => format!("{package}.{named}"),
        };
        if whole.len() <= AstIndex::LONGEST_NAME {
            self.package = whole;
        }
    }

    /// Record what is imported from token `from` up to `to`: a path, or in Scala
    /// several with one start, any of which can get another name.
    fn import(&mut self, from: usize, to: usize) {
        let text = self.text;
        let renames = |i: usize| text.is_word(i, "as") || text.kind(i) == Some(Kind::Arrow);
        let mut start = String::new();
        let mut path = String::new();
        let mut name = None;
        let mut at = from;
        while at <= to {
            let is_end = at == to || text.is(at, ',') || text.is(at, '}');
            // Nobody writes one that long, and what is in front of a list of names is
            // copied for each of them. Without it a name still means itself.
            if path.len() > AstIndex::LONGEST_NAME {
                path.clear();
                name = None;
            }
            if is_end && !path.is_empty() {
                let last = path.rsplit('.').next().unwrap_or(&path);
                let is_all = matches!(last, "*" | "_" | "given");
                self.imports.push(Import {
                    name: name.take().or_else(|| (!is_all).then(|| last.to_string())),
                    path: std::mem::take(&mut path),
                });
            }
            if at == to {
                break;
            }
            if text.is(at, '{') {
                start = std::mem::take(&mut path);
            } else if renames(at) {
                name = self.name(at + 1);
                at += 1;
            } else if !is_end {
                if path.is_empty() {
                    path.clone_from(&start);
                }
                path.push_str(&text.written(at, at + 1));
            }
            at += 1;
        }
    }

    fn is_test(&self, annotations: &[String], name: &str) -> bool {
        annotations
            .iter()
            .any(|a| is_test_annotation(a, self.in_test_file))
            || (self.in_test_file && name.starts_with("test"))
    }

    /// Whether token `i` starts the next declaration, after one on a line that is
    /// indented by `indent`.
    fn is_next(&self, i: usize, indent: usize) -> bool {
        let text = self.text;
        if !text.is_fresh(i) {
            return false;
        }
        let starts = self.language == Language::Kotlin
            && self.name(i + 1).is_some()
            && self.is_named(
                i,
                &[
                    "fun",
                    "val",
                    "var",
                    "class",
                    "interface",
                    "private",
                    "public",
                    "internal",
                    "protected",
                    "override",
                    "suspend",
                ],
            );
        starts
            || self
                .indents
                .get(text.line(i))
                .is_none_or(|by| *by <= indent)
    }

    /// The token after the declaration that goes on at `i`.
    fn end_of_statement(&self, i: usize, to: usize, indent: usize) -> usize {
        let mut at = i;
        while at < to {
            match self.text.kind(at) {
                Some(Kind::Mark(';')) => return at,
                _ if at > i && self.is_next(at, indent) => return at,
                Some(Kind::Mark('(' | '[' | '{')) => at = self.past(at, to),
                _ => at += 1,
            }
        }
        to
    }

    /// Read what starts at `start` and give the token after it. Lines and their
    /// indentation end what has no brace.
    fn kotlin_or_scala(&mut self, start: usize, to: usize, around: &Around) -> usize {
        let text = self.text;
        let is_kotlin = self.language == Language::Kotlin;
        let indent = self.indents.get(text.line(start)).copied().unwrap_or(0);
        let mut annotations: Vec<String> = Vec::new();
        let mut at = start;
        let mut declared = start;
        let mut is_abstract = false;
        loop {
            if at >= to {
                return at;
            }
            if text.is(at, '@') {
                let (past, name) = self.annotation(at, to);
                annotations.push(name);
                at = past;
                declared = at;
            } else if self.is_named(at, &MODIFIERS) && !self.is_package(at) {
                is_abstract |= text.is_word(at, "abstract");
                // `enum Color:` in Scala 3 has no `class`.
                if text.is_word(at, "enum") && !text.is_word(at + 1, "class") {
                    break;
                }
                at += 1;
                // `private[core]`, and what an extension is for.
                if text.is(at, '[') || (text.is(at, '(') && text.is_word(at - 1, "extension")) {
                    at = self.past(at, to);
                }
            } else {
                break;
            }
        }

        let Some(word) = text.word(at) else {
            // Something that is no declaration: an enum's constant, its body.
            return match text.kind(at) {
                Some(Kind::Mark('(' | '[' | '{')) => self.past(at, to),
                _ => at + 1,
            };
        };
        let word = if word == "fun" && text.is_word(at + 1, "interface") {
            at += 1;
            is_abstract = true;
            "interface".to_string()
        } else {
            word
        };
        let is_free = at == 0 || !(text.is(at - 1, ':') || text.is(at - 1, '.'));
        match word.as_str() {
            "package" | "import" => {
                let end = self.end_of_statement(at + 1, to, indent);
                match word.as_str() {
                    "package" => self.add_package(at + 1, end),
                    // Those of Scala are read apart.
                    _ if is_kotlin => self.import(at + 1, end),
                    _ => {}
                }
                end
            }
            "class" | "interface" | "trait" | "object" | "enum" if is_free => {
                is_abstract |= matches!(word.as_str(), "interface" | "trait");
                let parts = Parts {
                    start,
                    declared,
                    header: at,
                    end: to,
                    is_closed: true,
                };
                self.type_with_header(parts, to, indent, around, &annotations, is_abstract)
            }
            "fun" if is_kotlin => {
                let parts = Parts {
                    start,
                    declared,
                    header: at,
                    end: to,
                    is_closed: true,
                };
                self.function(parts, to, indent, around, &annotations)
            }
            "def" if !is_kotlin => {
                let parts = Parts {
                    start,
                    declared,
                    header: at,
                    end: to,
                    is_closed: true,
                };
                self.function(parts, to, indent, around, &annotations)
            }
            "val" | "var" | "typealias" | "type" | "given" | "constructor" => {
                let end = self.end_of_statement(at + 1, to, indent);
                let value = (at..end).find(|i| text.is(*i, '=') || text.is_word(*i, "by"));
                if annotations.iter().any(|a| INJECTED.contains(&a.as_str())) {
                    let named: Vec<usize> = (at..value.unwrap_or(end)).collect();
                    self.inject(around, &named);
                }
                // `val <T> List<T>.half: Int`, and `val (a, b) = pair`.
                let mut name = at + 1;
                if text.is(name, '<') {
                    name = self.past_angle(name);
                }
                let names: Vec<String> = if text.is(name, '(') {
                    (name..self.past(name, end))
                        .filter_map(|i| self.name(i))
                        .collect()
                } else {
                    while text.is(name + 1, '.') || text.is(name + 1, '<') {
                        name = match text.kind(name + 1) {
                            Some(Kind::Mark('.')) => name + 2,
                            _ => self.past_angle(name + 1),
                        };
                    }
                    self.name(name).into_iter().collect()
                };
                // `val gate = Gate()` says what it is as well as `val gate: Gate`.
                self.give(around, &names, name + 1, end);
                let runs_first =
                    value.is_some() || !annotations.is_empty() || word == "constructor";
                let parts = Parts {
                    start,
                    declared,
                    header: at,
                    end,
                    is_closed: true,
                };
                self.add_unit(around, names, &parts, runs_first, false);
                end
            }
            "init" if text.is(at + 1, '{') => {
                let parts = Parts {
                    start,
                    declared,
                    header: at,
                    end: self.past(at + 1, to),
                    is_closed: true,
                };
                self.add_unit(around, Vec::new(), &parts, true, false);
                parts.end
            }
            _ => at + 1,
        }
    }

    /// Whether the `package` at `i` is a clause and not half of a package object.
    fn is_package(&self, i: usize) -> bool {
        self.text.is_word(i, "package") && !self.text.is_word(i + 1, "object")
    }

    /// Read a type whose keyword is at `parts.header`.
    fn type_with_header(
        &mut self,
        mut parts: Parts,
        to: usize,
        indent: usize,
        around: &Around,
        annotations: &[String],
        is_abstract: bool,
    ) -> usize {
        let text = self.text;
        let is_kotlin = self.language == Language::Kotlin;
        let name = self.name(parts.header + 1);
        let mut at = parts.header + 1 + usize::from(name.is_some());
        let mut given: Vec<usize> = Vec::new();
        let mut asks = annotations.iter().any(|a| MANAGED.contains(&a.as_str()));
        let mut bases: Vec<String> = Vec::new();
        let mut expects_base = false;
        // Where the body starts and ends, and the token after it.
        let mut body = None;
        while at < to {
            let is_word = text.word(at).is_some();
            if self.is_next(at, indent)
                && !matches!(text.kind(at), Some(Kind::Mark('{' | ':' | '(' | ',')))
                && !self.is_named(at, &["extends", "with", "where", "derives"])
            {
                break;
            }
            match text.kind(at) {
                Some(Kind::Mark('{')) => {
                    let past = self.past(at, to);
                    let closed = text.past(at).is_some();
                    body = Some((at + 1, past - usize::from(closed), past));
                    break;
                }
                Some(Kind::Mark(';' | '}')) => break,
                Some(Kind::Mark(':')) if !is_kotlin && text.is_fresh(at + 1) => {
                    // Scala 3: what is indented below is the body.
                    let ends = |i: &usize| text.is_fresh(*i) && self.is_next(*i, indent);
                    let past = (at + 1..to).find(ends).unwrap_or(to);
                    body = Some((at + 1, past, past));
                    break;
                }
                Some(Kind::Mark('@')) => {
                    let (past, name) = self.annotation(at, to);
                    asks |= INJECTED.contains(&name.as_str());
                    at = past;
                    continue;
                }
                Some(Kind::Mark('(')) => {
                    if bases.is_empty() {
                        given.push(at);
                    }
                    at = self.past(at, to);
                    continue;
                }
                Some(Kind::Mark('[')) => {
                    at = self.past(at, to);
                    continue;
                }
                Some(Kind::Mark('<')) => {
                    at = self.past_angle(at);
                    continue;
                }
                Some(Kind::Mark(':')) => expects_base = true,
                Some(Kind::Mark(',')) => expects_base = !bases.is_empty(),
                _ if self.is_named(at, &["extends", "with"]) => expects_base = true,
                // `where T : Comparable<T>`, and `by lazy`.
                _ if self.is_named(at, &["where", "by", "derives"]) => {
                    expects_base = false;
                    if text.is_word(at, "where") {
                        at = (at..to)
                            .find(|i| text.is(*i, '{') || (*i > at && self.is_next(*i, indent)))
                            .unwrap_or(to);
                        continue;
                    }
                }
                _ if is_word && expects_base => {
                    let mut last = at;
                    while text.is(last + 1, '.') && text.name(last + 2).is_some() {
                        last += 2;
                    }
                    bases.push(self.dotted(at, last + 1));
                    expects_base = false;
                    at = last + 1;
                    continue;
                }
                _ => {}
            }
            at += 1;
        }
        let end = body.map_or(at, |(_, _, past)| past);
        let is_closed = body
            .is_none_or(|(first, _, _)| !text.is(first - 1, '{') || text.past(first - 1).is_some());
        let Some(name) = name else {
            // A companion's functions are called by the name of its class.
            if let Some((first, last, _)) = body {
                let around = Around {
                    is_closed: around.is_closed && is_closed,
                    ..around.clone()
                };
                self.walk(first, last, &around);
            }
            return end;
        };
        let inside = Around {
            path: path_in(around, &name),
            name,
            is_type: true,
            is_managed: asks,
            is_closed: around.is_closed && is_closed,
            unit: Some(self.units.len()),
        };
        let is_annotation =
            is_kotlin && (parts.declared..parts.header).any(|i| text.is_word(i, "annotation"));
        parts.header = body.map_or(at, |(first, _, _)| first - 1);
        parts.end = end;
        let unit = self.units.len();
        self.declare_type(around, &inside, &parts, bases, is_abstract);
        self.units[unit].is_annotation = is_annotation;
        for open in given {
            self.give_parameters(&inside, open);
            if asks {
                self.inject_parameters(&inside, open);
            }
        }
        if let Some((first, last, _)) = body {
            self.walk(first, last, &inside);
        }
        end
    }

    /// Read a function whose `fun` or `def` is at `parts.header`.
    fn function(
        &mut self,
        mut parts: Parts,
        to: usize,
        indent: usize,
        around: &Around,
        annotations: &[String],
    ) -> usize {
        let text = self.text;
        let is_kotlin = self.language == Language::Kotlin;
        let keyword = parts.header;
        let mut at = keyword + 1;
        let mut name = None;
        let mut named_at = at;
        while at < to {
            match text.kind(at) {
                Some(Kind::Mark('<')) => at = self.past_angle(at),
                // What an extension is for can be a function: `(A.() -> B).name`.
                Some(Kind::Mark('(')) if name.is_none() && is_kotlin => at = self.past(at, to),
                Some(Kind::Mark('.' | '?')) if is_kotlin => at += 1,
                Some(Kind::Word | Kind::Literal) if name.is_none() || text.is(at - 1, '.') => {
                    name = self.name(at);
                    named_at = at;
                    at += 1;
                }
                _ => break,
            }
        }
        // Several lists of parameters in Scala, and type parameters before them.
        while text.is(at, '(') || (!is_kotlin && text.is(at, '[')) {
            at = self.past(at, to);
        }
        let of = at;
        if text.is(at, ':') {
            at += 1;
            while at < to
                && !matches!(text.kind(at), Some(Kind::Mark('=' | '{' | ';' | '}')))
                && !(at > of + 1 && self.is_next(at, indent))
            {
                at = match text.kind(at) {
                    Some(Kind::Mark('(' | '[')) => self.past(at, to),
                    _ => at + 1,
                };
            }
        }
        let typed = at;
        parts.header = at;
        parts.is_closed = !text.is(at, '{') || text.past(at).is_some();
        parts.end = if text.is(at, '{') {
            self.past(at, to)
        } else if text.is(at, '=') {
            self.end_of_statement(at + 1, to, indent)
        } else {
            at
        };
        let end = parts.end;
        let Some(name) = name.filter(|name| name != "this") else {
            return end.max(at);
        };
        if annotations.iter().any(|a| INJECTED.contains(&a.as_str()))
            && let Some(open) = (keyword..of).find(|i| text.is(*i, '('))
        {
            self.inject_parameters(around, open);
        }
        // `fun open() = Gate()` does not say what it returns in any other way.
        let says = if typed > of { typed } else { end };
        if typed > of || text.is(typed, '=') {
            self.give(around, std::slice::from_ref(&name), of, says);
        }
        let is_test = self.is_test(annotations, &name);
        let runs_first = self.is_set_up(annotations, &name)
            || (parts.declared..keyword).any(|i| text.is_word(i, "override"));
        self.declare_member(around, (name, named_at), &parts, is_test, runs_first);
        end.max(at)
    }

    /// The names from token `from` up to `to` as they are written, without what an
    /// import is renamed to.
    fn dotted(&self, from: usize, to: usize) -> String {
        let to = (from..to)
            .find(|i| self.text.is_word(*i, "as"))
            .unwrap_or(to);
        if from >= to {
            return String::new();
        }
        let written = self.text.written(from, to);
        written.split_whitespace().collect()
    }

    /// The types in a header that come after `extends` or `implements`.
    fn bases(&self, head: &[usize]) -> Vec<String> {
        let text = self.text;
        let mut bases = Vec::new();
        let mut expects = false;
        let mut is_list = false;
        let mut at = 0;
        while at < head.len() {
            let i = head[at];
            if self.is_named(i, &["extends", "implements"]) {
                (expects, is_list) = (true, true);
            } else if text.is_word(i, "permits") {
                is_list = false;
            } else if text.is(i, ',') {
                expects = is_list;
            } else if expects && text.word(i).is_some() {
                let mut last = i;
                while text.is(last + 1, '.') && text.name(last + 2).is_some() {
                    last += 2;
                }
                bases.push(self.dotted(i, last + 1));
                expects = false;
                at += last - i;
            }
            at += 1;
        }
        bases
    }

    /// Record that `names`, in the type around them, give the types that are named from
    /// token `from` up to `to`: `Door` and `Gate` for `Map<Door, List<Gate>>`.
    fn give(&mut self, around: &Around, names: &[String], from: usize, to: usize) {
        let to = to.min(self.text.tokens.len());
        let mut types = BTreeSet::new();
        let mut at = from;
        while at < to {
            let (name, past) = self.type_at(at, to);
            types.extend(name);
            at = past;
        }
        if !types.is_empty() && !names.is_empty() {
            let given = Given {
                names: names.to_vec(),
                types: types.into_iter().collect(),
            };
            self.gives.push((around.path.clone(), given));
        }
    }

    /// The same for each of what a type is made from, `Report report` or
    /// `val report: Report`, in the brackets that open at `open`.
    fn give_parameters(&mut self, around: &Around, open: usize) {
        let text = self.text;
        let Some(past) = text.past(open) else {
            return;
        };
        let last = past - 1;
        let mut from = open + 1;
        let mut at = from;
        let mut colon = None;
        while at <= last {
            match text.kind(at) {
                Some(Kind::Mark('(' | '[' | '{')) => at = self.past(at, last),
                Some(Kind::Mark('<')) => at = self.past_angle(at),
                Some(Kind::Mark(':')) if colon.is_none() => {
                    colon = Some(at);
                    at += 1;
                }
                _ if at == last || text.is(at, ',') => {
                    let name = colon.unwrap_or(at).checked_sub(1);
                    if let Some((at_name, name)) = name.and_then(|i| Some((i, self.name(i)?))) {
                        let types = match colon {
                            Some(colon) => (colon, at),
                            None => (from, at_name),
                        };
                        self.give(around, &[name], types.0, types.1);
                    }
                    at += 1;
                    (from, colon) = (at, None);
                }
                _ => at += 1,
            }
        }
    }

    /// Record the types that these tokens name as given to the type around them.
    fn inject(&mut self, around: &Around, tokens: &[usize]) {
        if !around.is_type {
            return;
        }
        let (Some(&first), Some(&last)) = (tokens.first(), tokens.last()) else {
            return;
        };
        let mut at = first;
        while at <= last {
            if self.text.is(at, '@') {
                at = self.annotation(at, last + 1).0.max(at + 1);
                continue;
            }
            let (name, past) = self.type_at(at, last + 1);
            if let Some(name) = name {
                self.injected.push((around.path.clone(), name));
            }
            at = past;
        }
    }

    fn inject_parameters(&mut self, around: &Around, open: usize) {
        if let Some(past) = self.text.past(open) {
            let given: Vec<usize> = (open + 1..past - 1).collect();
            self.inject(around, &given);
        }
    }

    fn declare_type(
        &mut self,
        around: &Around,
        it: &Around,
        parts: &Parts,
        bases: Vec<String>,
        is_abstract: bool,
    ) {
        let ends = |names: &[&str]| names.iter().any(|end| it.name.ends_with(end));
        let is_test = self.in_test_file
            && (ends(&["Test", "Tests", "TestCase"])
                || (!is_abstract && ends(&["Spec", "Specs", "Suite", "IT"])));
        let unit = self.push_unit(around, vec![it.name.clone()], parts, false, false);
        let tokens = &self.text.tokens;
        let body = tokens
            .get(parts.header)
            .map_or(self.text.raw.len(), |t| t.start);
        self.units[unit].body = Some(body);
        self.units[unit].extends = !bases.is_empty();
        self.units[unit].key = (!it.path.is_empty()).then(|| it.path.clone());
        let one = Declared {
            unit,
            of: it.path.clone(),
            member: None,
            is_test,
            bases,
            is_closed: it.is_closed,
            ..self.placed(parts)
        };
        self.declared.push(one);
    }

    /// Add a method, of which the name is given with the token that it is.
    fn declare_member(
        &mut self,
        around: &Around,
        (name, at): (String, usize),
        parts: &Parts,
        is_test: bool,
        runs_first: bool,
    ) {
        let unit = self.add_unit(around, vec![name.clone()], parts, runs_first, is_test);
        self.units[unit].named_at = self.text.tokens.get(at).map(|token| token.start);
        let one = Declared {
            unit,
            of: around.path.clone(),
            member: Some(name),
            is_test,
            is_closed: around.is_closed && parts.is_closed,
            ..self.placed(parts)
        };
        self.declared.push(one);
    }

    fn placed(&self, parts: &Parts) -> Declared {
        let text = self.text;
        let end = parts.end.max(parts.declared + 1).min(text.tokens.len());
        let header = parts.header.clamp(parts.declared + 1, end);
        let first = text.line(parts.declared);
        // An annotation on the same line is a part of what is shown.
        let shown = (parts.start..=parts.declared)
            .find(|i| text.line(*i) == first)
            .unwrap_or(parts.declared);
        // `fun isOpen() = depth > 0` says more than what is before the `=`.
        let is_whole = text.is(header, '=') && text.is_short(shown, end);
        Declared {
            unit: 0,
            of: String::new(),
            member: None,
            is_test: false,
            first,
            header: text.last_line(header - 1),
            last: text.last_line(end - 1),
            span: (text.tokens[parts.start].start, text.tokens[end - 1].end),
            is_closed: parts.is_closed,
            signature: text.written(shown, if is_whole { end } else { header }),
            bases: Vec::new(),
        }
    }
}

impl AstIndex {
    pub(crate) fn parse_jvm_content(
        &self,
        file_path: &str,
        content: &str,
        nodes_count: &mut usize,
    ) {
        let ext = Self::extension_of(file_path);
        let language = match ext {
            "java" => Language::Java,
            "kt" => Language::Kotlin,
            _ => Language::Scala,
        };
        let clean_code = Self::strip_comments_and_strings(content, ext);
        let structure: Vec<&str> = clean_code.lines().collect();
        let raw: Vec<&str> = content.lines().collect();
        let strings = match language {
            Language::Java => Strings::Plain,
            _ => Strings::Template,
        };
        let text = Text::of(&structure, &raw, strings);
        let indent = |line: &&str| line.chars().take_while(|c| c.is_whitespace()).count();
        let mut reader = Reader {
            text: &text,
            language,
            in_test_file: Self::is_test_path_or_file(file_path),
            indents: raw.iter().map(indent).collect(),
            package: String::new(),
            imports: Vec::new(),
            has_module: false,
            declared: Vec::new(),
            gives: Vec::new(),
            injected: Vec::new(),
            local: BTreeSet::new(),
            units: Vec::new(),
            depth: 0,
        };
        // A function outside any type is the file's, close to what Kotlin does
        // itself: one in Gate.kt compiles into `GateKt`. The name of the file is
        // checked, since an owner that is no name once put paths into the keys.
        let stem = std::path::Path::new(file_path).file_stem();
        let stem = stem
            .and_then(|stem| stem.to_str())
            .filter(|stem| Self::is_valid_identifier(stem))
            .unwrap_or("");
        let file = Around {
            name: stem.to_string(),
            path: stem.to_string(),
            is_type: false,
            is_managed: false,
            is_closed: true,
            unit: None,
        };
        reader.walk(0, text.tokens.len(), &file);
        if language == Language::Scala {
            reader.all_imports();
        }
        let Reader {
            package,
            imports,
            has_module,
            declared,
            gives,
            injected,
            local,
            mut units,
            ..
        } = reader;
        let in_package = |path: &str| match package.as_str() {
            "" => path.to_string(),
            package => format!("{package}.{path}"),
        };
        for unit in &mut units {
            unit.key = unit.key.as_deref().map(in_package);
        }
        let of_type = |(of, it): (String, String)| (!of.is_empty()).then(|| (in_package(&of), it));
        let gives = gives.into_iter().filter(|(of, _)| !of.is_empty());
        let mut said = File {
            language,
            package: package.clone(),
            has_module,
            imports: Vec::new(),
            types: Vec::new(),
            gives: gives.map(|(of, it)| (in_package(&of), it)).collect(),
            injected: injected.into_iter().filter_map(of_type).collect(),
            local: local.into_iter().collect(),
        };
        let reading = Reading {
            language,
            in_test_file: Self::is_test_path_or_file(file_path),
            extends_inside: !said.local.is_empty(),
        };
        let mut uses = Uses::of(&text, &units, &imports, reading);

        let mut extents = Vec::new();
        // The one that has all that the file mentions, for those that would have to have
        // it too: when following took too long, and there is no type to fall back on.
        let mut has_all: Option<String> = None;
        for one in declared {
            if one.of.is_empty() {
                continue;
            }
            let of = in_package(&one.of);
            let key = match &one.member {
                Some(member) => format!("{of}::{member}"),
                None => of,
            };
            let mut deps = uses.by(one.unit);
            if uses.was_cut {
                match (uses.outermost(one.unit), &has_all) {
                    (Some(around), _) => deps.push(format!("{}::", in_package(around))),
                    (None, Some(other)) => deps.push(format!("{other}::")),
                    (None, None) => {
                        deps = uses.all();
                        has_all = Some(key.clone());
                    }
                }
            }
            if one.member.is_none() {
                said.types.push((key.clone(), one.bases));
            }

            let kind = match (one.is_test, &one.member) {
                (true, _) => "test",
                // The file's, and called by its own name and no other.
                (false, Some(_)) if units[one.unit].of.is_none() => "function",
                (false, Some(_)) => "method",
                (false, None) => "class",
            };
            let written: String = text.raw[one.span.0..one.span.1].iter().collect();
            self.index_node_at(
                &key,
                kind,
                &one.signature,
                &written,
                deps,
                Some((one.first, one.header)),
            );
            if one.is_closed {
                extents.push(Extent {
                    first: one.first,
                    last: one.last,
                    owner: Owner::Symbol { key, part_of: None },
                });
            }
            *nodes_count += 1;
        }
        self.record_extents(file_path, extents);
        drop(uses);
        said.imports = imports;
        let mut files = self.jvm_files.write().unwrap();
        files.insert(file_path.to_string(), said);
    }
}
