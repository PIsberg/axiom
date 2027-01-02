//! Who can run a method of Java, going by what it is called.
//!
//! The graph has for each declaration the types that its code can get to. So whoever mentions a
//! class was a user of each method in it, and a change to one of them was one for all who have
//! the class. Two things narrow that, and both are about a call tree, from a test down to the
//! code that changed:
//!
//! - **Somebody in it says the name of the class.** An object is made by `new Gate()`, a static
//!   method is called on `Gate`, and who is given one by `hall.gate()` runs a method that says
//!   `Gate`. Of those that can get to the class it is enough to go on from the ones that say so.
//! - **Somebody in it says the name of the method**, where nothing else can run it. That is not
//!   so for a constructor, for what has an annotation or can override something from outside of
//!   the tree, and for what is found by its name alone. Those are run by whoever has the class.
//!
//! What is not in Java says nothing here, and is a user wherever the graph has it as one.

use crate::change::Parts;
use crate::loads::{Loads, Met};
use crate::search::Unparsed;
use crate::trigram::ZoektIndex;
use crate::{AstIndex, strip};
use axiom_proto::AstNode;
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, RwLock};

type Word = u32;

#[derive(Default)]
pub(crate) struct JvmCalls {
    words: HashMap<String, Word>,
    /// For each symbol in Java the words in its own lines, in order.
    says: HashMap<Arc<str>, Box<[Word]>>,
    /// The same the other way round.
    said_by: HashMap<Word, Vec<Arc<str>>>,
    /// Who has a string that can be the name of a method, by that name.
    named: HashMap<Word, Vec<Arc<str>>>,
    /// The methods that are run by their name alone.
    by_name: HashSet<Arc<str>>,
    annotations: HashSet<Arc<str>>,
    /// Who asks a class for all its methods in a file that invokes some, or reads what is in the
    /// file of a class.
    has_any: Vec<Arc<str>>,
    /// What `carried` found.
    carried: RwLock<HashMap<Word, Option<Arc<Vec<Word>>>>>,
    /// The symbols of which the graph does not have every type that a call in them gives, by the
    /// words that they say.
    cut: HashMap<Word, Vec<Arc<str>>>,
    /// The symbols in each type and in those within it, and the type itself.
    members: HashMap<String, Vec<Arc<str>>>,
    /// What files without a parser name.
    outside: Outside,
    /// What is above and below each type.
    above: HashMap<String, Vec<String>>,
    below: HashMap<String, Vec<String>>,
}

/// The files without a parser in which a framework finds classes and methods, and where those are.
const NAMES_CODE: [&str; 13] = [
    ".factories",
    ".ftl",
    ".ftlh",
    ".groovy",
    ".html",
    ".imports",
    ".jsp",
    ".properties",
    ".vm",
    ".xhtml",
    ".xml",
    ".yaml",
    ".yml",
];
const IS_READ: [&str; 5] = [
    "/resources/",
    "/src/main/",
    "/src/test/",
    "/testdata/",
    "/WEB-INF/",
];

/// What files without a parser say about code.
#[derive(Default)]
pub(crate) struct Outside {
    /// What can be a method for whoever reads it, by its name.
    methods: HashSet<String>,
    /// The types, by their paths.
    types: HashSet<String>,
}

/// What each file of Java says, with the hash of the text that it was read from. Of a tree with
/// 3,000 files this takes as long as a scan, and an edit changes one of them.
pub(crate) type SaidByFile = HashMap<String, (blake3::Hash, Option<Arc<Said>>)>;

/// What a file says.
pub(crate) struct Said {
    /// Each word once. The symbols have their places here, or a long class would be copied for
    /// each of its methods.
    words: Vec<String>,
    /// What it imports.
    imports: Arc<Vec<String>>,
    symbols: Vec<Symbol>,
}

/// Words, each with a number.
#[derive(Default)]
struct Table {
    ids: HashMap<String, Word>,
    words: Vec<String>,
}

impl Table {
    fn id_of(&mut self, word: &str) -> Word {
        if let Some(id) = self.ids.get(word) {
            return *id;
        }
        let id = self.words.len() as Word;
        self.ids.insert(word.to_string(), id);
        self.words.push(word.to_string());
        id
    }
}

struct Symbol {
    key: Arc<str>,
    words: Vec<Word>,
    /// The words that stand in a string as the name of a method can.
    named: Vec<Word>,
    is_by_name: bool,
    /// Whether that is not so where something reads the properties of objects.
    is_property: bool,
    is_annotation: bool,
    has_any: bool,
}

/// What a class says of which the tests can go on from what another one left.
const GOES_ON: [&str; 3] = ["FixMethodOrder", "PER_CLASS", "TestMethodOrder"];

/// The annotations that say something to people and to the compiler.
const SAYS_NOTHING: [&str; 24] = [
    "CanIgnoreReturnValue",
    "CheckForNull",
    "CheckReturnValue",
    "Contract",
    "Deprecated",
    "Documented",
    "FunctionalInterface",
    "GuardedBy",
    "Inherited",
    "NonNull",
    "Nonnull",
    "NotNull",
    "Nullable",
    "NullMarked",
    "Override",
    "Repeatable",
    "Retention",
    "SafeVarargs",
    "SuppressFBWarnings",
    "SuppressWarnings",
    "Target",
    "UnknownNullability",
    "Unmodifiable",
    "VisibleForTesting",
];

/// The methods that the JDK or a runner calls without an interface that says so, or by
/// reflection.
const FOUND: [&str; 24] = [
    "agentmain",
    "clone",
    "compareTo",
    "equals",
    "finalize",
    "fromString",
    "hashCode",
    "main",
    "premain",
    "provider",
    "readExternal",
    "readObject",
    "readObjectNoData",
    "readResolve",
    "setUp",
    "suite",
    "tearDown",
    "toString",
    "valueOf",
    "values",
    "writeExternal",
    "writeObject",
    "writeReplace",
    "ordinal",
];

/// What gives the methods of a class without a name, and what runs one of them.
const ALL_METHODS: [&str; 4] = [
    "getDeclaredMethods",
    "getMethods",
    "findMethods",
    "doWithMethods",
];
const INVOKES: [&str; 5] = [
    "invoke",
    "invokeMethod",
    "invokeExact",
    "unreflect",
    "invokeWithArguments",
];

/// What reads the class file of a class, from ASM, Javassist, Byte Buddy and BCEL. ArchUnit reads
/// those of a whole package, and its tests always run.
const READS_CLASSES: [&str; 4] = [
    "ClassFileLocator",
    "ClassParser",
    "ClassPool",
    "ClassReader",
];

/// What gives the name of a class. With `.java` behind it that is its source.
const NAME_OF_A_CLASS: [&str; 4] = [
    "getCanonicalName",
    "getName",
    "getSimpleName",
    "getTypeName",
];

/// How code in C, C++ and Rust gets to a method of Java: `GetMethodID`, `GetStaticMethodID`, and
/// `call_method` of the crate `jni`.
const FROM_NATIVE: [&str; 3] = ["MethodID", "call_method", "call_static_method"];

/// What turns an object into something else by what its methods are called, or asks it for what
/// a string says: the packages of it, as an import starts.
const READS_PROPERTIES: [&str; 34] = [
    "com.alibaba.fastjson",
    "com.fasterxml.jackson",
    "com.github.mustachejava",
    "com.opencsv",
    "com.samskivert.mustache",
    "com.thoughtworks.xstream",
    "freemarker.",
    "groovy.",
    "io.micronaut",
    "io.quarkus",
    "jakarta.el",
    "jakarta.enterprise",
    "jakarta.faces",
    "jakarta.json.bind",
    "jakarta.persistence",
    "jakarta.ws.rs",
    "jakarta.xml.bind",
    "java.beans",
    "javax.management",
    "javax.persistence",
    "javax.ws.rs",
    "javax.xml.bind",
    "ognl.",
    "org.apache.commons.beanutils",
    "org.apache.velocity",
    "org.hamcrest.beans",
    "org.hibernate",
    "org.json.",
    "org.mapstruct",
    "org.modelmapper",
    "org.springframework",
    "org.thymeleaf",
    "org.yaml.snakeyaml",
    "tools.jackson",
];

/// Those of the types below that need no import.
const OF_JAVA_LANG: [&str; 17] = [
    "AssertionError",
    "AutoCloseable",
    "CharSequence",
    "Cloneable",
    "Comparable",
    "Enum",
    "Error",
    "Exception",
    "IllegalArgumentException",
    "IllegalStateException",
    "Iterable",
    "Object",
    "Record",
    "Runnable",
    "RuntimeException",
    "Throwable",
    "UnsupportedOperationException",
];

/// What the type of the JDK with this name can call on those that extend it, for the ones that
/// most others do. `imports` are those of the file, since a library can have a `Function` too.
fn called_by(name: &str, imports: &[String]) -> Option<&'static [&'static str]> {
    let explicit = imports
        .iter()
        .find(|path| path.rsplit('.').next() == Some(name));
    let is_jdk = match explicit {
        Some(path) => path.starts_with("java."),
        // No `*` hides what is in `java.lang`.
        None if OF_JAVA_LANG.contains(&name) => true,
        None => {
            let mut stars = imports.iter().filter(|path| path.ends_with('*')).peekable();
            stars.peek().is_some() && stars.all(|path| path.starts_with("java."))
        }
    };
    if !is_jdk {
        return None;
    }
    Some(match name {
        "Object" | "Record" | "Enum" | "Cloneable" | "Serializable" | "RandomAccess" => &[],
        "Runnable" => &["run"],
        "Callable" => &["call"],
        "Comparable" => &["compareTo"],
        "Comparator" => &["compare", "reversed", "thenComparing"],
        "AutoCloseable" | "Closeable" => &["close"],
        "Flushable" => &["flush"],
        "Iterable" => &["forEach", "iterator", "spliterator"],
        "Iterator" => &["forEachRemaining", "hasNext", "next", "remove"],
        "Supplier" => &["get"],
        "Consumer" | "BiConsumer" => &["accept", "andThen"],
        "Function" | "BiFunction" | "UnaryOperator" | "BinaryOperator" => {
            &["andThen", "apply", "compose"]
        }
        "Predicate" | "BiPredicate" => &["and", "negate", "or", "test"],
        "CharSequence" => &[
            "charAt",
            "chars",
            "codePoints",
            "isEmpty",
            "length",
            "subSequence",
        ],
        "Throwable"
        | "Exception"
        | "RuntimeException"
        | "Error"
        | "IllegalStateException"
        | "IllegalArgumentException"
        | "IOException"
        | "UnsupportedOperationException"
        | "AssertionError"
        | "ExecutionException" => &[
            "addSuppressed",
            "fillInStackTrace",
            "getCause",
            "getLocalizedMessage",
            "getMessage",
            "getStackTrace",
            "getSuppressed",
            "initCause",
            "printStackTrace",
            "setStackTrace",
        ],
        _ => return None,
    })
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

fn words_of(line: &str) -> impl Iterator<Item = &str> {
    let words = line.split(|c: char| !in_word(c));
    words.filter(|word| !word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit()))
}

/// The words of a text that can be the name of a method for whoever reads it: `"open"`,
/// `"a.Gate#open"`, `method='open'`, `${gate.open()}`.
pub(crate) fn names_in(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices(['"', '\'', '(', '}', ')', '\n', ','])
        .map(|(at, _)| &text[..at])
        .chain([text])
        .filter_map(|before| {
            let word = before.len()
                - before
                    .chars()
                    .rev()
                    .take_while(|c| in_word(*c))
                    .map(char::len_utf8)
                    .sum::<usize>();
            let (before, word) = before.split_at(word);
            let starts = before.ends_with(['"', '\'', '#', '.', ':', '{', '$', ',']);
            (starts && !word.is_empty()).then_some(word)
        })
}

/// Whether a string on a line is the name of a file that ends so, or the end of one.
fn names_a_file(line: &str, end: &str) -> bool {
    let strings = line.split('"').skip(1).step_by(2);
    strings
        .into_iter()
        .any(|text| text.ends_with(end) && !text.contains(' '))
}

/// What a declaration says before its body, without comments and strings.
fn head_of(code: &[&str]) -> String {
    let mut head = String::new();
    let mut depth = 0i64;
    for c in code.iter().flat_map(|line| line.chars().chain([' '])) {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            '{' | ';' if depth == 0 => break,
            _ => {}
        }
        head.push(c);
    }
    head
}

/// The names of the annotations in a head.
fn annotations_in(head: &str) -> impl Iterator<Item = &str> {
    head.split('@').skip(1).map(|rest| {
        let rest = rest.trim_start();
        let end = rest.find(|c| !in_word(c) && c != '.');
        let path = &rest[..end.unwrap_or(rest.len())];
        path.rsplit('.').next().unwrap_or(path)
    })
}

/// Whether something has an annotation that somebody could look for. `tags` says that those of
/// VibeTags are in the file, which the compiler drops.
fn is_marked(head: &str, tags: bool) -> bool {
    annotations_in(head).any(|name| {
        !SAYS_NOTHING.contains(&name) && name != "interface" && !(tags && name.starts_with("AI"))
    })
}

/// Whether nothing but its name runs the method with this head, as far as that shows.
///
/// That a constructor is called by the name of its class, which the class says itself, makes it one
/// for whoever has that.
fn is_by_name(name: &str, head: &str, tags: bool) -> bool {
    let mut places = head
        .match_indices(name)
        .map(|(at, _)| (&head[..at], &head[at + name.len()..]));
    places.any(|(before, after)| !before.ends_with(in_word) && after.trim_start().starts_with('('))
        && !FOUND.contains(&name)
        && !is_marked(head, tags)
}

/// Whether a method is one that is found by what it is called: a getter, a setter, or what
/// gives a part of a record.
fn is_property(name: &str, head: &str, in_a_record: bool) -> bool {
    let is_part = head.contains(&format!("{name}()"));
    let is_named = ["get", "is", "set"].iter().any(|start| {
        let rest = name.strip_prefix(start);
        rest.is_some_and(|rest| rest.starts_with(|c: char| !c.is_lowercase()))
    });
    !words_of(head).any(|word| word == "private") && (is_named || in_a_record && is_part)
}

/// The members of types that a file imports, each with the names of the types that it is in, or
/// nothing where it is all that they have.
fn imported_members<'a>(code: &[&'a str]) -> Vec<(Option<&'a str>, Vec<&'a str>)> {
    let imports = code
        .iter()
        .filter_map(|line| line.trim_start().strip_prefix("import static "));
    let imports = imports.filter_map(|path| path.split(';').next()?.trim().rsplit_once('.'));
    let imports = imports.map(|(types, member)| {
        let types = types.split('.').map(str::trim);
        let types = types.filter(|name| name.starts_with(char::is_uppercase));
        (
            Some(member.trim()).filter(|member| *member != "*"),
            types.collect(),
        )
    });
    imports.collect()
}

/// How many words the symbols of one file may have. What people wrote has 20,000. Where several
/// symbols share a line each has all of it, so a file on one line would have their product.
const MOST_WORDS: usize = 4_000_000;

/// What the symbols of a file say, or nothing of one with more in it than is followed. Those are
/// then unknown, and users of all that the graph has them for.
fn said(file: &str, content: &str) -> Option<Said> {
    let text = strip::without_comments(content, "java");
    let code = AstIndex::strip_comments_and_strings(content, "java");
    let code: Vec<&str> = code.lines().collect();
    let parts = Parts::of(file, "java", &text);
    let tags = content.contains("se.deversity.vibetags.annotations");
    let count = parts.keys.len();
    let mut table = Table::default();
    let (mut words, mut named) = (vec![Vec::new(); count], vec![Vec::new(); count]);
    let (mut class_files, mut sources) = (vec![false; count], vec![false; count]);
    let mut budget = MOST_WORDS;
    for (line, of) in parts.raw.iter().zip(&parts.of_line) {
        // What is in a string is a word as well, since a class can be found by that.
        // `a.Gate$Key` is the name that the JVM has for `a.Gate.Key`.
        let here = words_of(line).flat_map(|word| {
            let parts = word.split('$').filter(|part| part.len() < word.len());
            parts.filter(|part| !part.is_empty()).chain([word])
        });
        let says: Vec<Word> = here.map(|word| table.id_of(word)).collect();
        let names: Vec<Word> = match line.contains('"') {
            true => names_in(line).map(|word| table.id_of(word)).collect(),
            false => Vec::new(),
        };
        budget = budget.checked_sub(of.len() * (says.len() + names.len()))?;
        let (class_file, source) = (names_a_file(line, ".class"), names_a_file(line, ".java"));
        for i in of {
            words[*i].extend(&says);
            named[*i].extend(&names);
            class_files[*i] |= class_file;
            sources[*i] |= source;
        }
    }
    for of_one in words.iter_mut().chain(&mut named) {
        of_one.sort_unstable();
        of_one.dedup();
    }
    let mut brought: Vec<Vec<Word>> = vec![Vec::new(); count];
    for (member, types) in imported_members(&code) {
        let member = member.map(|member| table.id_of(member));
        let types: Vec<Word> = types.into_iter().map(|name| table.id_of(name)).collect();
        budget = budget.checked_sub(count)?;
        for (words, brought) in words.iter().zip(&mut brought) {
            if member.is_none_or(|member| words.binary_search(&member).is_ok()) {
                budget = budget.checked_sub(types.len())?;
                brought.extend(&types);
            }
        }
    }

    let code_of = |(first, last): &(usize, usize)| {
        let last = (*last).min(code.len());
        &code[(first - 1).min(last)..last]
    };
    let heads: Vec<String> = parts
        .lines
        .iter()
        .map(|lines| head_of(code_of(lines)))
        .collect();
    let is_record = |head: &String| words_of(head).any(|word| word == "record");
    let records = parts.keys.iter().zip(&heads);
    let records: HashSet<&str> = records
        .filter(|(key, head)| !key.contains("::") && is_record(head))
        .map(|(key, _)| key.as_str())
        .collect();
    let invokes = code
        .iter()
        .flat_map(|line| words_of(line))
        .any(|word| INVOKES.contains(&word));
    let all_methods = ALL_METHODS.map(|name| table.id_of(name));
    let reads_classes = READS_CLASSES.map(|name| table.id_of(name));
    let name_of_a_class = NAME_OF_A_CLASS.map(|name| table.id_of(name));
    let symbols = (0..count).map(|i| {
        let (key, head) = (&parts.keys[i], &heads[i]);
        let method = key.split_once("::");
        let says = |word: &Word| words[i].binary_search(word).is_ok();
        Symbol {
            key: key.as_str().into(),
            named: std::mem::take(&mut named[i]),
            is_by_name: method.is_some_and(|(_, name)| is_by_name(name, head, tags)),
            is_property: method
                .is_some_and(|(of, name)| is_property(name, head, records.contains(of))),
            is_annotation: !key.contains("::") && head.contains("@interface"),
            has_any: invokes && all_methods.iter().any(says)
                || class_files[i]
                || reads_classes.iter().any(says)
                || sources[i] && name_of_a_class.iter().any(says),
            words: words[i].iter().chain(&brought[i]).copied().collect(),
        }
    });
    let symbols = symbols.collect();
    let imports = code
        .iter()
        .filter_map(|line| line.trim_start().strip_prefix("import "));
    let imports = imports.map(|path| path.split(';').next().unwrap_or(path).trim().to_string());
    Some(Said {
        imports: Arc::new(imports.collect()),
        words: table.words,
        symbols,
    })
}

impl JvmCalls {
    fn word(&mut self, word: &str) -> Word {
        if let Some(id) = self.words.get(word) {
            return *id;
        }
        let id = self.words.len() as Word;
        self.words.insert(word.to_string(), id);
        id
    }

    /// Whether a symbol says this in its own lines. Of one that is not in Java nobody knows.
    fn says(&self, symbol: &str, word: &str) -> bool {
        let Some(says) = self.says.get(symbol) else {
            return true;
        };
        let word = self.words.get(word);
        word.is_some_and(|word| says.binary_search(word).is_ok())
    }

    /// Whether whoever gets to a type does so here, and not only behind something else that
    /// it has.
    fn is_user(&self, user: &str, of_type: &str) -> bool {
        let Some(says) = self.says.get(user) else {
            return true;
        };
        let names = self.carried(of_type);
        names.is_none_or(|names| names.iter().any(|name| says.binary_search(name).is_ok()))
    }

    /// The name of a type, and of each annotation that carries it, by another one or itself. Of
    /// one that is in too many nothing is said.
    fn carried(&self, of_type: &str) -> Option<Arc<Vec<Word>>> {
        let first = self.words.get(AstIndex::simple_name_of(of_type))?;
        if let Some(names) = self.carried.read().unwrap().get(first) {
            return names.clone();
        }
        let mut names = vec![*first];
        let mut at = 0;
        while let Some(name) = names.get(at).filter(|_| names.len() <= MOST_CARRIERS) {
            let by = self.said_by.get(name).into_iter().flatten();
            let by = by.filter(|by| self.annotations.contains(*by));
            for name in by.filter_map(|by| self.words.get(AstIndex::simple_name_of(by))) {
                if names.len() <= MOST_CARRIERS && !names.contains(name) {
                    names.push(*name);
                }
            }
            at += 1;
        }
        let names = Some(Arc::new(names)).filter(|names| names.len() <= MOST_CARRIERS);
        let mut known = self.carried.write().unwrap();
        known.insert(*first, names.clone());
        names
    }

    pub(crate) fn knows(&self, symbol: &str) -> bool {
        self.says.contains_key(symbol)
    }

    /// Who says a word and has one of these types, or is in one.
    ///
    /// That is asked from the side on which there are less. With always the same one, a name that
    /// many methods have costs the square of how many.
    fn who_says(&self, word: Word, family: &HashSet<&str>, graph: &Graph) -> Vec<Arc<str>> {
        let said = self.said_by.get(&word).map_or(0, Vec::len);
        let have = |key: &&str| {
            let users = graph.rev.get(*key).map_or(0, Vec::len);
            users + self.members.get(*key).map_or(0, Vec::len)
        };
        match said < family.iter().map(have).sum() {
            true => self.those_that_say_it(word, family, graph),
            false => self.those_that_have_one(word, family, graph),
        }
    }

    fn those_that_say_it(
        &self,
        word: Word,
        family: &HashSet<&str>,
        graph: &Graph,
    ) -> Vec<Arc<str>> {
        // Who is in a type calls its methods without a word about it. The type itself counts as
        // well, since a block, a field and the short constructor of a record are a part of that.
        let is_beside = |user: &str| {
            let of = user.split("::").next().unwrap_or(user);
            types_around(of).any(|of| family.contains(of))
        };
        let has_type = |user: &str| {
            let node = graph.nodes.get(user);
            let mut deps = node.iter().flat_map(|node| &node.dependencies);
            deps.any(|dep| family.contains(dep.as_str()))
        };
        let users = self.said_by.get(&word).into_iter().flatten();
        let users = users.filter(|user| is_beside(user) || has_type(user));
        users.cloned().collect()
    }

    /// The same, from the other side.
    fn those_that_have_one(
        &self,
        word: Word,
        family: &HashSet<&str>,
        graph: &Graph,
    ) -> Vec<Arc<str>> {
        let says = |user: &&Arc<str>| {
            let says = self.says.get(&***user);
            says.is_some_and(|says| says.binary_search(&word).is_ok())
        };
        let users = family.iter().flat_map(|key| {
            let users = graph.rev.get(*key).into_iter().flatten();
            users.chain(self.members.get(*key).into_iter().flatten())
        });
        users.filter(says).cloned().collect()
    }

    /// Who can call a method by its name, where the types that it can be called on are not too
    /// many.
    fn callers(&self, method: &str, graph: &Graph) -> Option<Vec<Arc<str>>> {
        let (owner, name) = method.split_once("::")?;
        let family = self.family(owner)?;
        let word = self.words.get(name)?;
        let mut users = self.who_says(*word, &family, graph);
        users.retain(|user| &**user != method);
        if self.cut.contains_key(word) {
            users.push(Arc::from(format!("{CUT}{name}")));
        }
        if self.named.contains_key(word) {
            users.push(Arc::from(format!("{NAMED}{name}")));
        }
        // A test is for who says its class, see `those_that_run`.
        if !self.has_any.is_empty() && !graph.is_test(method) {
            users.push(Arc::from(ANY));
        }
        // Who is in Kotlin and Scala, where a name is not all that calls a method.
        let mut users_of_type = family
            .iter()
            .filter_map(|key| graph.rev.get(*key))
            .flatten();
        if users_of_type.any(|user| !self.knows(user)) {
            users.push(Arc::from(format!("{OTHERS}{owner}")));
        }
        users.sort();
        users.dedup();
        Some(users)
    }

    /// Who can run the tests in a class without the name of one: `selectClass(GateTest.class)`.
    ///
    /// A class below it is asked for itself. In the class a field says it too, for its logger, and
    /// that runs nothing and would be for all tests there.
    fn those_that_run(&self, class: &str, graph: &Graph) -> Vec<Arc<str>> {
        let below = closure([class], &self.below).unwrap_or_default();
        let runs = |user: &str| match user.split_once("::") {
            None => !below.contains(user),
            Some((of, _)) => {
                !types_around(of).any(|of| of == class)
                    || graph.is_test(user)
                    || self.by_name.contains(user)
            }
        };
        let users = [class, AstIndex::simple_name_of(class)];
        let users = users.iter().filter_map(|name| graph.rev.get(*name));
        let users = users.flatten().filter(|user| self.is_user(user, class));
        users.filter(|user| runs(user)).cloned().collect()
    }

    /// The users that many methods have in common, when this stands for some.
    fn in_common(&self, key: &str, graph: &Graph) -> Option<Vec<Arc<str>>> {
        if key == ANY {
            return Some(self.has_any.clone());
        }
        if let Some(of) = key.strip_prefix(SAID) {
            return Some(self.those_that_run(of, graph));
        }
        for (mark, by_name) in [(NAMED, &self.named), (CUT, &self.cut)] {
            if let Some(name) = key.strip_prefix(mark) {
                return by_name.get(self.words.get(name)?).cloned();
            }
        }
        let family = self.family(key.strip_prefix(OTHERS)?)?;
        let users = family
            .iter()
            .filter_map(|key| graph.rev.get(*key))
            .flatten();
        let mut users: Vec<Arc<str>> = users.filter(|user| !self.knows(user)).cloned().collect();
        users.sort();
        users.dedup();
        Some(users)
    }

    /// The methods of each type that code from outside of the tree can call, by a type that is
    /// above one below it. Nothing stands for all of them.
    fn asked_from_outside(
        &self,
        nodes: &HashMap<String, AstNode>,
        imports: &HashMap<Arc<str>, Vec<Arc<Vec<String>>>>,
    ) -> HashMap<&str, Asked> {
        let mut asked: HashMap<&str, Asked> = HashMap::new();
        for (type_, above) in &self.above {
            let outside = || above.iter().filter(|key| !nodes.contains_key(*key));
            let asks = || {
                let mut asks = Some(BTreeSet::new());
                // Of a type in another language it is not known what it imports.
                let imports = imports.get(type_.as_str());
                for name in outside() {
                    let asks = asks.as_mut()?;
                    for imports in imports? {
                        asks.extend(called_by(name, imports)?);
                    }
                }
                asks
            };
            asked.insert(type_, asks());
        }
        // A type has what those above it have, and then what those below it have.
        for next in [&self.below, &self.above] {
            let mut waiting: Vec<&str> = asked.keys().copied().collect();
            while let Some(from) = waiting.pop() {
                let asks = asked[from].clone();
                let next = next.get(from).into_iter().flatten();
                for to in next.filter(|key| nodes.contains_key(*key)) {
                    let to_it = asked.entry(to).or_insert_with(|| Some(BTreeSet::new()));
                    let is_more = match (to_it.as_mut(), &asks) {
                        (None, _) => false,
                        (Some(_), None) => {
                            *to_it = None;
                            true
                        }
                        (Some(to_it), Some(asks)) => {
                            let before = to_it.len();
                            to_it.extend(asks);
                            to_it.len() > before
                        }
                    };
                    if is_more {
                        waiting.push(to);
                    }
                }
            }
        }
        asked
    }

    /// The types that a method of this one can be called on, each by its key and by its name.
    fn family<'a>(&'a self, owner: &'a str) -> Option<HashSet<&'a str>> {
        let all = closure(closure([owner], &self.below)?, &self.above)?;
        let names: Vec<&str> = all
            .iter()
            .map(|key| AstIndex::simple_name_of(key))
            .collect();
        Some(all.into_iter().chain(names).collect())
    }
}

/// The methods that code from outside can call, or nothing where that can be any.
type Asked = Option<BTreeSet<&'static str>>;

/// These stand for the users that many methods have in common: two in front of the name of a method,
/// one for all methods, and two in front of a type. No symbol has such a key. With an edge from each of
/// those users to each of those methods there are as many as the product of both.
const NAMED: &str = "\"";
const CUT: &str = "|";
const ANY: &str = "*";
const OTHERS: &str = "?";
const SAID: &str = "~";

/// How many annotations may carry one type, and how many types may be above and below one. With
/// more of them whoever has the type counts.
const MOST_CARRIERS: usize = 100;
const MOST_IN_A_FAMILY: usize = 500;

/// The graph as a walk reads it.
struct Graph<'a> {
    index: &'a AstIndex,
    loads: &'a Loads,
    nodes: &'a HashMap<String, AstNode>,
    rev: &'a HashMap<String, Vec<Arc<str>>>,
    files: &'a HashMap<String, String>,
    /// The tests in each type and in those within it.
    tests_in: HashMap<&'a str, Vec<&'a str>>,
}

/// Which tests can get to a symbol, by way of others.
#[derive(Default)]
struct Users {
    /// These themselves.
    tests: Vec<String>,
    /// Whoever can get to one of these.
    any_of: Vec<Arc<str>>,
    /// And to this as well, if there is one.
    and: Option<Arc<str>>,
    /// Everybody, as far as that shows.
    everybody: bool,
}

impl Graph<'_> {
    fn is_test(&self, key: &str) -> bool {
        self.nodes.get(key).is_some_and(|node| node.kind == "test")
    }

    fn users(&self, key: &str) -> Users {
        let calls = &self.loads.jvm_calls;
        if let Some(any_of) = calls.in_common(key, self) {
            return Users {
                any_of,
                ..Users::default()
            };
        }
        if !calls.knows(key) {
            let mut users = Users::default();
            if self.is_test(key) {
                users.tests.push(key.to_string());
            }
            for name in AstIndex::names_of(key) {
                users.any_of.extend(self.index.users_of(name, self.rev));
            }
            let whole = self.rev.get(&format!("{key}::"));
            users.any_of.extend(whole.into_iter().flatten().cloned());
            self.add_loads(key, &mut users);
            return users;
        }
        let Some((owner, _)) = key.split_once("::") else {
            return self.users_of_type(key);
        };
        let of_type = || Users {
            any_of: vec![Arc::from(owner)],
            ..Users::default()
        };
        if self.is_test(key) {
            let mut users = of_type();
            if let Some(callers) = calls.callers(key, self) {
                users.any_of = callers;
            }
            users.tests.push(key.to_string());
            match closure([owner], &calls.below) {
                Some(below) => {
                    let says = below.iter().copied().chain(types_around(owner).skip(1));
                    let says = says.filter(|one| self.nodes.contains_key(*one));
                    users
                        .any_of
                        .extend(says.map(|one| Arc::from(format!("{SAID}{one}"))));
                    let below = below.into_iter().filter(|one| self.is_test(one));
                    users.tests.extend(below.map(str::to_string));
                }
                None => users.everybody = true,
            }
            if GOES_ON.iter().any(|word| calls.says(owner, word)) {
                let beside = self.tests_in.get(owner).into_iter().flatten();
                users.tests.extend(beside.map(|test| test.to_string()));
            }
            return users;
        }
        if !calls.by_name.contains(key) {
            return of_type();
        }
        match calls
            .callers(key, self)
            .filter(|callers| !callers.is_empty())
        {
            Some(any_of) => Users {
                any_of,
                and: Some(Arc::from(owner)),
                ..Users::default()
            },
            None => of_type(),
        }
    }

    fn users_of_type(&self, key: &str) -> Users {
        let calls = &self.loads.jvm_calls;
        let simple = AstIndex::simple_name_of(key);
        let mut from = Users {
            everybody: calls.outside.types.contains(key),
            ..Users::default()
        };
        if self.is_test(key) {
            from.tests.push(key.to_string());
        }
        // What a class has runs for each test in it.
        let here = self.tests_in.get(key).into_iter().flatten();
        from.tests.extend(here.map(|test| test.to_string()));
        for name in [key, simple] {
            let users = self.rev.get(name).into_iter().flatten();
            from.any_of
                .extend(users.filter(|user| calls.is_user(user, key)).cloned());
            from.any_of.extend(self.index.given(name));
        }
        self.add_loads(key, &mut from);
        from
    }

    /// Who runs something that nobody calls.
    fn add_loads(&self, key: &str, from: &mut Users) {
        let (Some(node), Some(file)) = (self.nodes.get(key), self.files.get(key)) else {
            return;
        };
        let found = self.loads.run(key, node, file, &mut Met::default());
        from.everybody |= !found.below.is_empty() || !found.whole.is_empty();
        from.any_of.extend(found.symbols.into_iter().map(Arc::from));
        let index = self.index.file_to_symbols.read().unwrap();
        let here = found
            .files
            .iter()
            .filter_map(|file| index.get(file))
            .flatten();
        from.tests
            .extend(here.filter(|key| self.is_test(key)).cloned());
        for service in found.services {
            match self.nodes.contains_key(&service.name) {
                true => from.any_of.push(Arc::from(service.name.as_str())),
                false => from.everybody = true,
            }
        }
    }
}

/// Some of the tests, one bit for each.
type Tests = Box<[u64]>;

/// Adds the tests of one to another, and says whether that had not all of them.
fn add(to: &mut [u64], from: impl Iterator<Item = u64>) -> bool {
    let mut is_more = false;
    for (to, from) in to.iter_mut().zip(from) {
        is_more |= from & !*to != 0;
        *to |= from;
    }
    is_more
}

/// A symbol on the way from the tests to one that changed.
#[derive(Default)]
struct Place {
    /// The tests that get here by nobody else, by their bits.
    own: Vec<usize>,
    everybody: bool,
    and: Option<usize>,
    /// The symbols that this is one of `any_of` for, and those it is `and` for.
    callees: Vec<usize>,
    members: Vec<usize>,
    /// Those of the tests looked at now that can get to one of `any_of`.
    called: Tests,
    /// Those of them that can get to `and`, too.
    tests: Tests,
}

impl Place {
    /// Has each test that can get to one of its callers and to its type, which are these.
    fn keep_both(&mut self, of_type: &[u64]) -> bool {
        let both = self
            .called
            .iter()
            .zip(of_type)
            .map(|(called, and)| called & and);
        add(&mut self.tests, both)
    }
}

/// How much memory the tests of all places may take at once.
const MOST_BYTES: usize = 256 << 20;

#[derive(Default)]
struct Places {
    ids: HashMap<Arc<str>, usize>,
    all: Vec<Place>,
    /// Those of which nobody looked yet who can get to them.
    next: Vec<Arc<str>>,
}

impl Places {
    fn id_of(&mut self, key: &Arc<str>) -> usize {
        if let Some(id) = self.ids.get(key) {
            return *id;
        }
        self.all.push(Place::default());
        self.next.push(key.clone());
        self.ids.insert(key.clone(), self.all.len() - 1);
        self.all.len() - 1
    }

    /// Adds all that leads to the symbols that are there. `bits` has the bit of each test.
    fn follow(&mut self, graph: &Graph, bits: &HashMap<&str, usize>) {
        let mut done = 0;
        while !self.next.is_empty() {
            let here = std::mem::take(&mut self.next);
            let users: Vec<Users> = here.par_iter().map(|key| graph.users(key)).collect();
            for (at, users) in (done..).zip(users) {
                let own = users
                    .tests
                    .iter()
                    .filter_map(|test| bits.get(test.as_str()));
                self.all[at].own = own.copied().collect();
                self.all[at].everybody = users.everybody;
                if let Some(and) = users.and {
                    let and = self.id_of(&and);
                    self.all[at].and = Some(and);
                    self.all[and].members.push(at);
                }
                for user in &users.any_of {
                    let user = self.id_of(user);
                    if user != at {
                        self.all[user].callees.push(at);
                    }
                }
            }
            done += here.len();
        }
    }

    /// The places so that each comes after those that hand on to it, where they are in no circle.
    fn in_order(&self) -> Vec<usize> {
        let mut is_met = vec![false; self.all.len()];
        let mut order = Vec::with_capacity(self.all.len());
        for start in 0..self.all.len() {
            // A place, and how many of those after it have been looked at.
            let mut way = vec![(start, 0)];
            while let Some((at, looked_at)) = way.pop() {
                if looked_at == 0 && std::mem::replace(&mut is_met[at], true) {
                    continue;
                }
                let place = &self.all[at];
                let mut after = place.callees.iter().chain(&place.members).skip(looked_at);
                match after.position(|to| !is_met[*to]) {
                    Some(skipped) => {
                        let looked_at = looked_at + skipped + 1;
                        way.push((at, looked_at));
                        let to = place
                            .callees
                            .iter()
                            .chain(&place.members)
                            .nth(looked_at - 1);
                        way.extend(to.map(|to| (*to, 0)));
                    }
                    None => order.push(at),
                }
            }
        }
        order.reverse();
        order
    }

    /// Lets each hand on those of these tests that it has, until nobody has more to hand on.
    ///
    /// In the order of the calls one round does it but for circles. Going on from whoever got more
    /// last took 30 s for the 24,500 symbols and 861,000 edges of a project with 10,900 tests.
    fn spread(&mut self, order: &[usize], tests: Range<usize>) {
        let none = vec![0u64; tests.len().div_ceil(64)];
        let mut all = vec![u64::MAX; none.len()];
        if let Some(last) = all.last_mut().filter(|_| !tests.len().is_multiple_of(64)) {
            *last = (1 << (tests.len() % 64)) - 1;
        }
        let mut has_more = vec![false; self.all.len()];
        for (at, place) in self.all.iter_mut().enumerate() {
            place.called = if place.everybody { &all } else { &none }.as_slice().into();
            for test in place.own.iter().filter(|test| tests.contains(test)) {
                let bit = test - tests.start;
                place.called[bit / 64] |= 1 << (bit % 64);
            }
            place.tests = match place.and {
                Some(_) => none.as_slice().into(),
                None => place.called.clone(),
            };
            has_more[at] = place.tests.iter().any(|tests| *tests != 0);
        }
        while has_more.contains(&true) {
            for at in order {
                if std::mem::take(&mut has_more[*at]) {
                    self.hand_on(*at, &mut has_more);
                }
            }
        }
    }

    fn hand_on(&mut self, at: usize, has_more: &mut [bool]) {
        let tests = std::mem::take(&mut self.all[at].tests);
        let callees = std::mem::take(&mut self.all[at].callees);
        let members = std::mem::take(&mut self.all[at].members);
        for to in &callees {
            let to_it = &mut self.all[*to];
            if add(&mut to_it.called, tests.iter().copied()) {
                has_more[*to] |= match to_it.and {
                    None => add(&mut to_it.tests, tests.iter().copied()),
                    Some(and) if and == at => to_it.keep_both(&tests),
                    Some(and) => {
                        let of_type = std::mem::take(&mut self.all[and].tests);
                        let is_more = self.all[*to].keep_both(&of_type);
                        self.all[and].tests = of_type;
                        is_more
                    }
                };
            }
        }
        for to in &members {
            has_more[*to] |= self.all[*to].keep_both(&tests);
        }
        let place = &mut self.all[at];
        (place.tests, place.callees, place.members) = (tests, callees, members);
    }
}

/// A type and those around it, as far as the key goes.
fn types_around(key: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(key), |key| {
        key.rsplit_once('.').map(|(around, _)| around)
    })
}

/// These and all that is behind them, unless that is too much.
fn closure<'a>(
    from: impl IntoIterator<Item = &'a str>,
    next: &'a HashMap<String, Vec<String>>,
) -> Option<HashSet<&'a str>> {
    let mut all = HashSet::new();
    let mut waiting: Vec<&str> = from.into_iter().collect();
    while let Some(one) = waiting.pop() {
        if all.contains(one) {
            continue;
        }
        if all.len() == MOST_IN_A_FAMILY {
            return None;
        }
        waiting.extend(next.get(one).into_iter().flatten().map(String::as_str));
        all.insert(one);
    }
    Some(all)
}

impl AstIndex {
    /// Of the tests that were found for some symbols in Java, keeps those that can get to one of
    /// them by the names that are said on the way.
    ///
    /// The second result has the symbols that none gets to like that. What is not understood
    /// about them is no reason to leave a test out.
    pub(crate) fn keep_those_that_call<'a>(
        &self,
        symbols: &[&'a str],
        loads: &Loads,
        found: &BTreeSet<String>,
    ) -> (BTreeSet<String>, Vec<&'a str>) {
        let nodes = self.nodes.read().unwrap();
        let rev = self.reverse_deps.read().unwrap();
        let files = self.symbol_to_file.read().unwrap();
        let bits = found.iter().enumerate();
        let bits: HashMap<&str, usize> = bits.map(|(bit, test)| (test.as_str(), bit)).collect();
        let mut tests_in: HashMap<&str, Vec<&str>> = HashMap::new();
        for test in found {
            let mut of = test.split_once("::").map(|(owner, _)| owner);
            while let Some(owner) = of.filter(|owner| nodes.contains_key(*owner)) {
                tests_in.entry(owner).or_default().push(test);
                of = owner.rsplit_once('.').map(|(around, _)| around);
            }
        }
        let graph = Graph {
            index: self,
            loads,
            nodes: &nodes,
            rev: &rev,
            files: &files,
            tests_in,
        };
        let mut places = Places::default();
        let ids = symbols.iter().map(|key| places.id_of(&Arc::from(*key)));
        let ids: Vec<usize> = ids.collect();
        places.follow(&graph, &bits);
        let order = places.in_order();

        let mut kept = vec![0u64; found.len().div_ceil(64)];
        // Where the callers of a symbol lead to no test, those are asked that can get to its type.
        let mut of_type: Vec<Option<Vec<u64>>> = vec![Some(vec![0; kept.len()]); ids.len()];
        // Two sets for each place, with a bit for each test.
        let at_once = (MOST_BYTES / 16 / places.all.len().max(1)).max(1);
        for (step, kept) in kept.chunks_mut(at_once).enumerate() {
            let words = step * at_once..step * at_once + kept.len();
            let tests = words.start * 64..(words.end * 64).min(found.len());
            places.spread(&order, tests);
            for (at, of_type) in ids.iter().zip(&mut of_type) {
                let place = &places.all[*at];
                if place.tests.iter().any(|tests| *tests != 0) {
                    add(kept, place.tests.iter().copied());
                    *of_type = None;
                } else if let (Some(of_type), Some(and)) = (of_type, place.and) {
                    let tests = places.all[and].tests.iter().copied();
                    add(&mut of_type[words.clone()], tests);
                }
            }
        }
        let mut without = Vec::new();
        for (key, tests) in symbols.iter().zip(of_type) {
            if let Some(tests) = tests
                && !add(&mut kept, tests.iter().copied())
                && tests.iter().all(|tests| *tests == 0)
            {
                without.push(*key);
            }
        }
        let tests = found.iter().enumerate();
        let tests = tests.filter(|(bit, _)| kept[bit / 64] >> (bit % 64) & 1 == 1);
        (tests.map(|(_, test)| test.clone()).collect(), without)
    }

    /// The files without a parser that can make an object of a class or call a method by name.
    pub(crate) fn files_outside(&self) -> Vec<Unparsed> {
        self.without_parser(|key| {
            // What is there for people names a lot and runs nothing, and neither does a build.
            let key = format!("/{key}");
            NAMES_CODE.iter().any(|end| key.ends_with(end))
                && IS_READ.iter().any(|at| key.contains(at))
        })
    }

    /// What those name, or nothing when there is one that is not read. It can name anything.
    pub(crate) fn names_outside(files: &[Unparsed]) -> Option<Outside> {
        let names = |file: &Unparsed| {
            let text = file.text()?;
            // Groovy calls by any word, and a list of types has no marks around them.
            let is_list = [".groovy", ".factories", ".imports"];
            let methods: HashSet<String> = match is_list.iter().any(|end| file.key.ends_with(end)) {
                true => words_of(&text).map(str::to_string).collect(),
                false => names_in(&text).map(str::to_string).collect(),
            };
            // A type is named with its package.
            let paths = text.split(|c: char| !in_word(c) && c != '.');
            let paths =
                paths.filter(|path| path.contains('.') && path.contains(char::is_uppercase));
            let paths = paths.map(|path| path.trim_matches('.').replace('$', "."));
            let types: HashSet<String> = paths.collect();
            Some((methods, types))
        };
        let mut outside = Outside::default();
        for (methods, types) in files.par_iter().map(names).collect::<Option<Vec<_>>>()? {
            outside.methods.extend(methods);
            outside.types.extend(types);
        }
        Some(outside)
    }

    pub(crate) fn read_jvm_calls(
        &self,
        paths: &[String],
        texts: &ZoektIndex,
        outside: Option<Outside>,
    ) -> JvmCalls {
        let Some(outside) = outside else {
            return JvmCalls::default();
        };
        let nodes = self.nodes.read().unwrap();
        let java = paths.par_iter().filter(|path| path.ends_with(".java"));
        let before = std::mem::take(&mut *self.jvm_said.write().unwrap());
        let read = |path: &String| {
            let content = texts.text_of(path).unwrap_or("");
            let digest = blake3::hash(content.as_bytes());
            let known = before.get(path).filter(|(of, _)| *of == digest);
            let found = match known {
                Some((_, known)) => known.clone(),
                None => said(path, content).map(Arc::new),
            };
            (path.clone(), (digest, found))
        };
        let files: SaidByFile = java.map(read).collect();
        drop(before);
        *self.jvm_said.write().unwrap() = files.clone();
        let Some(mut files) = files
            .into_iter()
            .map(|(path, (_, said))| Some((path, said?)))
            .collect::<Option<Vec<(String, Arc<Said>)>>>()
        else {
            // That one of them says too much to be followed can hide any call.
            return JvmCalls::default();
        };
        files.sort_by(|(a, _), (b, _)| a.cmp(b));
        let reads_properties = paths.par_iter().any(|path| {
            let text = texts.text_of(path).unwrap_or("");
            let mut imports = text
                .lines()
                .filter_map(|line| line.trim_start().strip_prefix("import "));
            Self::JVM.contains(&Self::extension_of(path))
                && imports.any(|import| {
                    let mut starts = READS_PROPERTIES.iter();
                    starts.any(|start| import.trim_start().starts_with(start))
                })
        });
        let mut calls = JvmCalls {
            above: self.type_hierarchy.read().unwrap().clone(),
            ..JvmCalls::default()
        };
        for (type_, above) in &calls.above {
            for one in above {
                let below = calls.below.entry(one.clone()).or_default();
                below.push(type_.clone());
            }
        }
        let (mut by_name, mut others) = (HashSet::new(), HashSet::new());
        let mut imports: HashMap<Arc<str>, Vec<Arc<Vec<String>>>> = HashMap::new();
        for (_, file) in files {
            let ids: Vec<Word> = file.words.iter().map(|word| calls.word(word)).collect();
            for symbol in &file.symbols {
                let key = symbol.key.clone();
                let of_it = match symbol.is_by_name && !(symbol.is_property && reads_properties) {
                    true => &mut by_name,
                    false => &mut others,
                };
                of_it.insert(key.clone());
                if !key.contains("::") {
                    let of_type = imports.entry(key.clone()).or_default();
                    of_type.push(file.imports.clone());
                }
                if symbol.is_annotation {
                    calls.annotations.insert(key.clone());
                }
                if symbol.has_any {
                    calls.has_any.push(key.clone());
                }
                for name in &symbol.named {
                    let name = ids[*name as usize];
                    calls.named.entry(name).or_default().push(key.clone());
                }
                let mut words: Vec<Word> = symbol
                    .words
                    .iter()
                    .map(|word| ids[*word as usize])
                    .collect();
                words.extend(calls.says.get(&key).into_iter().flatten());
                words.sort_unstable();
                words.dedup();
                calls.says.insert(key, words.into());
            }
        }
        // Who reads a property by a string says `"turns"` for `getTurns`.
        let strings: Vec<Word> = calls.named.keys().copied().collect();
        let is_string: HashSet<Word> = strings.into_iter().collect();
        let mut names: Vec<(String, Word)> = calls
            .words
            .iter()
            .map(|(name, id)| (name.clone(), *id))
            .collect();
        names.retain(|(_, id)| is_string.contains(id));
        names.sort();
        for (name, id) in names {
            let mut letters = name.chars();
            let first = letters.next().into_iter().flat_map(char::to_uppercase);
            let property: String = first.chain(letters).collect();
            for start in ["get", "is", "set"] {
                let Some(accessor) = calls.words.get(&format!("{start}{property}")).copied() else {
                    continue;
                };
                let by = calls.named[&id].clone();
                calls.named.entry(accessor).or_default().extend(by);
            }
        }
        calls.outside = outside;
        // Native code asks for a method by its name in a string.
        let native = paths.par_iter().filter(|path| {
            let text = texts.text_of(path).unwrap_or("");
            !Self::JVM.contains(&Self::extension_of(path))
                && FROM_NATIVE.iter().any(|word| text.contains(word))
        });
        let native = native.flat_map_iter(|path| names_in(texts.text_of(path).unwrap_or("")));
        let native: Vec<String> = native.map(str::to_string).collect();
        calls.outside.methods.extend(native);
        let is_cut = |key: &str| {
            let node = nodes.get(key);
            node.is_some_and(|node| node.dependencies.iter().any(|dep| dep.ends_with("::")))
        };
        let mut keys: Vec<Arc<str>> = calls.says.keys().cloned().collect();
        keys.sort();
        for key in keys {
            let is_cut = is_cut(&key);
            for word in &calls.says[&key] {
                calls.said_by.entry(*word).or_default().push(key.clone());
                if is_cut {
                    calls.cut.entry(*word).or_default().push(key.clone());
                }
            }
            let of = key.split("::").next().unwrap_or(&key);
            for of in types_around(of).take_while(|of| nodes.contains_key(*of)) {
                let members = calls.members.entry(of.to_string()).or_default();
                members.push(key.clone());
            }
        }
        let asked = calls.asked_from_outside(&nodes, &imports);
        let mut found = HashSet::new();
        for method in by_name.difference(&others) {
            let Some((owner, name)) = method.split_once("::") else {
                continue;
            };
            let is_asked = match asked.get(owner) {
                Some(Some(asks)) => asks.contains(name),
                Some(None) => true,
                None => false,
            };
            let node = nodes.get(&**method);
            let is_method = node.is_some_and(|node| node.kind == "method");
            let is_test = nodes.get(owner).is_some_and(|node| node.kind == "test");
            if is_method && !is_test && !is_asked && !calls.outside.methods.contains(name) {
                found.insert(method.clone());
            }
        }
        drop(asked);
        calls.by_name = found;
        calls
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// There are two ways to the callers of a method, and which one is taken goes by how many
    /// there are. A small tree sees one of them, so that a hole in the other one would not show.
    #[test]
    fn both_ways_to_the_callers_give_the_same() {
        let code = "package p;
record Id(int a) {
  Id { check(); }
  static void check() {}
}
class Gate {
  int a = check();
  static { check(); }
  static int check() { return 1; }
  void go() { check(); }
  class Key { { check(); } void turn() { check(); } }
}
class Door extends Gate {
  int b = check();
  void open() { check(); }
  class Lock { void turn() { check(); } }
}
class Hall {
  void of(Gate gate) { gate.check(); }
  void by(Door door) { door.check(); }
  void with(Gate gate) {}
  void check() {}
}";
        let root = std::env::temp_dir().join(format!("axiom-ways-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("All.java"), code).unwrap();
        let index = AstIndex::new();
        let scanned = index.scan_directory(&root);
        std::fs::remove_dir_all(&root).unwrap();
        scanned.unwrap();
        let loads = index.loads();
        let calls = &loads.jvm_calls;
        let graph = Graph {
            index: &index,
            loads: &loads,
            nodes: &index.nodes.read().unwrap(),
            rev: &index.reverse_deps.read().unwrap(),
            files: &index.symbol_to_file.read().unwrap(),
            tests_in: HashMap::new(),
        };
        let word = calls.words["check"];
        for (owner, count) in [("p.Id", 2), ("p.Gate", 11), ("p.Hall", 3)] {
            let family = calls.family(owner).unwrap();
            let sorted = |users: Vec<Arc<str>>| users.into_iter().collect::<BTreeSet<_>>();
            let one = sorted(calls.those_that_say_it(word, &family, &graph));
            let other = sorted(calls.those_that_have_one(word, &family, &graph));
            assert_eq!(one, other, "{owner}");
            assert_eq!(one.len(), count, "{owner}: {one:?}");
        }
    }

    /// What is handed on in order and in portions is what going round until nothing changes gives.
    #[test]
    fn spreading_gives_the_least_answer() {
        // A generator that is the same each time, so that a failure can be looked at.
        let mut state = 7usize;
        let mut up_to = |below: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) % below
        };
        for round in 0..200 {
            let (count, tests) = (2 + up_to(30), 1 + up_to(300));
            let mut places = Places::default();
            places.all.resize_with(count, Place::default);
            for at in 0..count {
                for _ in 0..up_to(4) {
                    let to = up_to(count);
                    if to != at {
                        places.all[at].callees.push(to);
                    }
                }
                let and = up_to(count);
                if up_to(3) == 0 && and != at {
                    places.all[at].and = Some(and);
                    places.all[and].members.push(at);
                }
                places.all[at].everybody = up_to(40) == 0;
                if up_to(3) == 0 {
                    places.all[at].own.push(up_to(tests));
                }
            }

            let mut expected = vec![BTreeSet::new(); count];
            let mut is_more = true;
            while is_more {
                is_more = false;
                for at in 0..count {
                    let place = &places.all[at];
                    let mut has: BTreeSet<usize> = place.own.iter().copied().collect();
                    if place.everybody {
                        has.extend(0..tests);
                    }
                    for (user, other) in places.all.iter().enumerate() {
                        if other.callees.contains(&at) {
                            has.extend(&expected[user]);
                        }
                    }
                    if let Some(and) = place.and {
                        has = has.intersection(&expected[and]).copied().collect();
                    }
                    is_more |= has != expected[at];
                    expected[at] = has;
                }
            }

            let order = places.in_order();
            let mut seen = order.clone();
            seen.sort_unstable();
            assert_eq!(seen, Vec::from_iter(0..count), "round {round}");
            for words in [1, 2, 5] {
                let mut found = vec![BTreeSet::new(); count];
                for from in (0..tests).step_by(words * 64) {
                    places.spread(&order, from..(from + words * 64).min(tests));
                    for (place, found) in places.all.iter().zip(&mut found) {
                        let bits = (0..place.tests.len() * 64)
                            .filter(|bit| place.tests[bit / 64] >> (bit % 64) & 1 == 1);
                        found.extend(bits.map(|bit| bit + from));
                    }
                }
                assert_eq!(found, expected, "round {round}, {words} words at once");
            }
        }
    }
}
