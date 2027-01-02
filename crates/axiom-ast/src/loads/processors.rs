//! Whom an annotation processor is for.
//!
//! The compiler runs it, and no test does. Its service is one of the JDK, and who asks for such a
//! one is not known, so it was for every test of Java. And it has what it writes in strings, which
//! led every change in what it writes about to those as well: in a project of 325 tests nearly
//! each method of the main classes selected all of them.
//!
//! What it writes is a class that the tree does not have. So it is for who has something with one
//! of its annotations, for who names a class that is nowhere, and for who starts a compiler. That
//! goes only for one that says its annotations and does nothing but write classes.

use super::Service;
use crate::trigram::ZoektIndex;
use crate::{AstIndex, strip};
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap, HashSet};

const PROCESSOR: &str = "javax.annotation.processing.Processor";
const SAYS_ITS_ANNOTATIONS: &str = "@SupportedAnnotationTypes(";

/// What one can write or change that is found by more than the name of a class.
const GOES_FURTHER: [&str; 6] = [
    "createResource",
    "getSupportedAnnotationTypes",
    "com.sun.tools",
    "java.io.File",
    "java.nio.file",
    // It writes its files as resources.
    "kotlinpoet",
];

/// How code starts a compiler, or a program that can have one in it.
const COMPILES: [&str; 9] = [
    "GradleRunner",
    "JavaCompiler",
    "JavacTask",
    "KotlinCompilation",
    "ProcessBuilder",
    "ToolProvider",
    "getRuntime().exec(",
    "\"javac\"",
    "testing.compile",
];

/// The public types of `java.lang` in JDK 27, which nobody imports. One that is not in here looks
/// like a class that is nowhere, and that selects a test too many.
const OF_JAVA_LANG: &str = "\
    AbstractMethodError Appendable ArithmeticException ArrayIndexOutOfBoundsException \
    ArrayStoreException AssertionError AutoCloseable Boolean BootstrapMethodError Byte \
    CharSequence Character Class ClassCastException ClassCircularityError ClassFormatError \
    ClassLoader ClassNotFoundException ClassValue CloneNotSupportedException Cloneable \
    Comparable Deprecated Double Enum EnumConstantNotPresentException Error Exception \
    ExceptionInInitializerError Float FunctionalInterface IO IllegalAccessError \
    IllegalAccessException IllegalArgumentException IllegalCallerException \
    IllegalMonitorStateException IllegalStateException IllegalThreadStateException \
    IncompatibleClassChangeError IndexOutOfBoundsException InheritableThreadLocal \
    InstantiationError InstantiationException Integer InternalError InterruptedException \
    Iterable LayerInstantiationException LazyConstant LinkageError Long MatchException Math \
    Module ModuleLayer NegativeArraySizeException NoClassDefFoundError NoSuchFieldError \
    NoSuchFieldException NoSuchMethodError NoSuchMethodException NullPointerException Number \
    NumberFormatException Object OutOfMemoryError Override Package Process ProcessBuilder \
    ProcessHandle Readable Record ReflectiveOperationException Runnable Runtime RuntimeException \
    RuntimePermission SafeVarargs ScopedValue SecurityException SecurityManager Short \
    StackOverflowError StackTraceElement StackWalker StrictMath String StringBuffer \
    StringBuilder StringIndexOutOfBoundsException SuppressWarnings System Thread ThreadDeath \
    ThreadGroup ThreadLocal Throwable TypeNotPresentException UnknownError UnsatisfiedLinkError \
    UnsupportedClassVersionError UnsupportedOperationException VerifyError VirtualMachineError \
    Void WrongThreadException";

/// What Kotlin and Scala have beside those.
const OF_KOTLIN_AND_SCALA: &str = "\
    Annotation Any AnyRef AnyVal Array ArrayDeque ArrayList BigDecimal BigInt BooleanArray \
    ByteArray Char CharArray Collection DeprecationLevel DoubleArray Either FloatArray Function \
    Grouping HashMap HashSet Int IntArray IntRange Iterator JvmField JvmInline JvmName \
    JvmOverloads JvmStatic Lazy LazyList Left LinkedHashMap LinkedHashSet List ListIterator \
    LongArray LongRange Map MutableCollection MutableIterable MutableIterator MutableList \
    MutableMap MutableSet Nil None NotImplementedError Nothing Null OptIn Option Pair Product \
    Random Range Regex RequiresOptIn Result Right RuntimeException Seq Sequence Serializable \
    Set ShortArray Some Stream StringContext Suppress Synchronized Throws Transient Triple \
    UByte UInt ULong UShort Unit Vector Volatile";

/// What the tree declares: its types by their keys, what is around each by its last name, and its
/// packages.
struct Declared<'a> {
    types: HashSet<&'a str>,
    types_of: HashMap<&'a str, Vec<&'a str>>,
    packages: HashSet<&'a str>,
    /// Pieces of the names that a processor gives to what it writes, and whole ones.
    pieces: HashSet<&'a str>,
    told: HashSet<&'a str>,
}

impl Declared<'_> {
    fn has_a_piece(&self, name: &str) -> bool {
        self.told.contains(name) || self.pieces.iter().any(|piece| name.contains(piece))
    }

    /// Whether a name can be one of a class that is made: most have that of a class in them.
    fn looks_made(&self, name: &str) -> bool {
        let of_types = &mut self.types_of.keys().filter(|name| name.len() > 2);
        self.has_a_piece(name) || of_types.any(|of_type| name.contains(of_type))
    }

    /// The type in a path, and whether the tree would have it there and does not: it is in a package
    /// of the tree, or in one below that which nobody wrote.
    fn of_path<'p>(&self, path: &'p str) -> Option<(&'p str, bool)> {
        let (mut package, mut rest) = ("", path);
        loop {
            let name = rest.split('.').next()?;
            if is_type(name) {
                let end = path.len() - rest.len() + name.len();
                let mut around =
                    std::iter::successors(Some(package), |it| Some(it.rsplit_once('.')?.0));
                let is_below = around.any(|it| self.packages.contains(it));
                return Some((name, is_below && !self.types.contains(&path[..end])));
            }
            rest = rest.split_once('.')?.1;
            package = path[..path.len() - rest.len()].trim_end_matches('.');
        }
    }

    /// Whether a string is the name of a class that is made, or the end of one.
    fn is_made_by_name(&self, name: &str) -> bool {
        let last = name.rsplit('.').next().unwrap_or(name);
        !self.types.contains(name)
            && !is_of_the_library(name)
            && (self.of_path(name).is_some_and(|(_, is_made)| is_made)
                || self.pieces.iter().any(|piece| last.contains(piece)))
    }
}

fn is_of_the_library(path: &str) -> bool {
    let libraries = ["java.", "javax.", "kotlin."];
    libraries.iter().any(|library| path.starts_with(library))
}

fn is_of_java_lang(name: &str) -> bool {
    OF_JAVA_LANG.split(' ').any(|one| one == name)
}

fn is_of_kotlin_or_scala(name: &str) -> bool {
    OF_KOTLIN_AND_SCALA.split(' ').any(|one| one == name)
}

impl Service {
    pub(super) fn is_processor(&self) -> bool {
        self.name == PROCESSOR
    }
}

impl AstIndex {
    /// The types that an annotation of AutoService registers, which makes the file for it.
    pub(super) fn registered(&self, paths: &[String], texts: &ZoektIndex) -> Vec<Service> {
        const REGISTERS: &str = "AutoService(";
        let of_file = |path: &String| -> Option<Vec<Service>> {
            let text = texts.text_of(path)?;
            let is_jvm = Self::JVM.contains(&Self::extension_of(path));
            if !is_jvm || Self::is_for_tests(path) || !text.contains(REGISTERS) {
                return None;
            }
            let code = Self::strip_comments_and_strings(text, Self::extension_of(path));
            let import_of = |name: &str| {
                let mut lines = code
                    .lines()
                    .filter_map(|line| line.trim().strip_prefix("import "));
                lines.find_map(|line| {
                    let path = line.trim_end_matches([';', ' ']);
                    (path.rsplit('.').next() == Some(name)).then(|| path.to_string())
                })
            };
            let package = code
                .lines()
                .find_map(|line| line.trim().strip_prefix("package "));
            let package = package.map_or("", |line| line.trim_end_matches([';', ' ']));
            let of_file = self.file_to_symbols.read().unwrap();
            let types = of_file.get(path)?.iter().filter(|key| !key.contains("::"));
            let types: Vec<&String> = types.collect();
            let mut found = Vec::new();
            for (at, _) in code.match_indices(REGISTERS) {
                let (services, rest) = code[at + REGISTERS.len()..].split_once(')')?;
                let words = rest.split(|c: char| !(c.is_alphanumeric() || c == '_'));
                let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
                // Another annotation can have a `Gate.class` before it.
                let by = words.windows(2).find_map(|words| {
                    let is_type = matches!(words[0], "class" | "record" | "enum" | "object");
                    let named = |key: &&&String| is_type && Self::simple_name_of(key) == words[1];
                    types.iter().find(named)
                })?;
                for service in services.split(',') {
                    let name =
                        service.trim_matches(|c: char| c.is_whitespace() || "{}[]".contains(c));
                    let name = name.trim_end_matches(".class").trim_end_matches("::class");
                    let name = match name.contains('.') {
                        true => name.to_string(),
                        false => import_of(name).unwrap_or_else(|| format!("{package}.{name}")),
                    };
                    found.push(Service {
                        name,
                        by: by.to_string(),
                        only_in: None,
                    });
                }
            }
            Some(found)
        };
        paths.par_iter().filter_map(of_file).flatten().collect()
    }

    /// The symbols that one of Java's own services is for, where it is an annotation processor of
    /// which that can be told. What they name and what leads to them is for the walk.
    pub(super) fn users_of_processor(
        &self,
        service: &Service,
        paths: &[String],
        texts: &ZoektIndex,
    ) -> Option<Vec<String>> {
        let by = self
            .file_of_key(&service.by)
            .filter(|_| service.is_processor())?;
        let text = texts.text_of(&by)?;
        let nodes = self.nodes.read().unwrap();
        let mut annotations: BTreeSet<&str> = BTreeSet::new();
        for name in annotations_of(&strip::without_comments(text, Self::extension_of(&by)))? {
            annotations.insert(nodes.get_key_value(name.as_str())?.0);
        }

        // What belongs to it, and whatever else has to do with processors.
        let module = &by[..by.find("src/main/")?];
        let is_here =
            |path: &str| path.starts_with(module) && path[module.len()..].starts_with("src/main/");
        let mut own = Vec::new();
        for path in paths {
            let is_jvm = Self::JVM.contains(&Self::extension_of(path));
            let Some(text) = texts
                .text_of(path)
                .filter(|_| is_jvm && !Self::is_for_tests(path))
            else {
                continue;
            };
            if is_here(path) || text.contains("javax.annotation.processing") {
                if GOES_FURTHER.iter().any(|word| text.contains(word)) {
                    return None;
                }
                own.push(text);
            }
        }
        // It can ask for more annotations than those it is started for.
        let of_name = |c: char| c.is_alphanumeric() || c == '_';
        let words: HashSet<&str> = own
            .iter()
            .flat_map(|text| text.split(|c| !of_name(c)))
            .collect();
        let is_annotation = |signature: &str| {
            signature.contains("@interface") || signature.contains("annotation class")
        };
        annotations.extend(nodes.iter().filter_map(|(key, node)| {
            let is_one = node.signature.as_deref().is_some_and(is_annotation);
            (is_one && words.contains(Self::simple_name_of(key))).then_some(key.as_str())
        }));

        let types = nodes
            .keys()
            .map(String::as_str)
            .filter(|key| !key.contains("::") && !key.contains('/'));
        let types: HashSet<&str> = types.collect();
        let mut types_of: HashMap<&str, Vec<&str>> = HashMap::new();
        for key in &types {
            let around = key.rsplit_once('.').map_or("", |(around, _)| around);
            let all = types_of.entry(Self::simple_name_of(key)).or_default();
            all.push(around);
        }
        let mut declared = Declared {
            pieces: HashSet::new(),
            told: HashSet::new(),
            types_of,
            packages: types
                .iter()
                .filter_map(|key| Some(key.rsplit_once('.')?.0))
                .collect(),
            types,
        };
        // What it writes has a name that it has a piece of in a string, or one that somebody tells
        // it beside an annotation.
        declared.pieces = own
            .iter()
            .flat_map(|text| names_in_strings(text))
            .filter(|text| !is_of_java_lang(text))
            .collect();
        let of_annotation: Vec<&str> = annotations
            .iter()
            .map(|key| Self::simple_name_of(key))
            .collect();
        let texts_of_jvm = paths
            .iter()
            .filter(|path| Self::JVM.contains(&Self::extension_of(path)))
            .filter_map(|path| texts.text_of(path));
        let has_one = |text: &&str| of_annotation.iter().any(|name| text.contains(name));
        declared.told = texts_of_jvm
            .filter(has_one)
            .flat_map(names_in_strings)
            .collect();
        let users = |path: &String| {
            let is_jvm = Self::JVM.contains(&Self::extension_of(path));
            let text = texts.text_of(path).filter(|_| is_jvm && !is_here(path))?;
            let lines = lines_for(path, text, &declared);
            (!lines.is_empty()).then(|| Self::symbols_on_lines(path, text, &lines))
        };
        let users: BTreeSet<String> = paths.par_iter().filter_map(users).flatten().collect();
        Some(
            annotations
                .into_iter()
                .map(str::to_string)
                .chain(users)
                .collect(),
        )
    }
}

/// The strings of a text that can be the name of a type, or the end of one: what comes after the
/// name of another in `"%sWrapper"` and `"${name}Wrapper"`.
fn names_in_strings(text: &str) -> impl Iterator<Item = &str> {
    let of_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.');
    let strings = text
        .lines()
        .flat_map(|line| line.split('"').skip(1).step_by(2));
    let ends = strings.map(|text| {
        text.rsplit('}')
            .next()
            .unwrap_or(text)
            .trim_start_matches("%s")
    });
    ends.filter(move |text| {
        text.len() > 3 && text.chars().all(of_name) && text.contains(|c: char| c.is_uppercase())
    })
}

/// The annotations that a processor says it is started for, where it says them all in strings.
fn annotations_of(code: &str) -> Option<Vec<String>> {
    let (_, rest) = code.split_once(SAYS_ITS_ANNOTATIONS)?;
    let (said, _) = rest.split_once(')')?;
    let mut found = Vec::new();
    for (i, part) in said.split('"').enumerate() {
        if i % 2 == 1 {
            found.push(part.replace('$', "."));
        } else if !part
            .replace("value", "")
            .chars()
            .all(|c| c.is_whitespace() || "{},=".contains(c))
        {
            return None;
        }
    }
    (!found.is_empty()).then_some(found)
}

/// The lines of a file that name a class which is nowhere, or that start a compiler.
fn lines_for(path: &str, text: &str, declared: &Declared) -> Vec<usize> {
    let extension = AstIndex::extension_of(path);
    let code = AstIndex::strip_comments_and_strings(text, extension);
    let after = |start: &'static str| {
        let lines = code
            .lines()
            .filter_map(move |line| line.trim().strip_prefix(start));
        lines.map(|rest| rest.trim_end_matches([';', ' ']))
    };
    let package = after("package ").next().unwrap_or("");
    let (mut made, mut explained): (HashSet<&str>, HashSet<&str>) = Default::default();
    // What is brought in by a star, and whether that can be from outside or is a class that is made.
    let (mut stars, mut from_outside, mut is_all) = (HashSet::new(), false, false);
    for import in after("import ") {
        let (import, is_static) = match import.strip_prefix("static ") {
            Some(import) => (import, true),
            None => (import, false),
        };
        let last = import.rsplit(['.', ' ']).next().unwrap_or(import);
        let star = import.strip_suffix(".*").or(import.strip_suffix("._"));
        if let Some((name, is_made)) = declared.of_path(import) {
            let is_known = is_of_the_library(import) || declared.types_of.contains_key(name);
            if is_made || !is_known && declared.has_a_piece(name) {
                // What is imported of it can have any name.
                made.extend([name, last]);
                is_all |= star.is_some();
                continue;
            }
        }
        // Scala brings in several at once, `a.{Gate, Key}`.
        explained.extend(import.split(|c: char| !(c.is_alphanumeric() || c == '_')));
        from_outside |= !is_static && star.is_some_and(|path| !declared.packages.contains(path));
        stars.extend(star);
    }
    // A type of the tree that the file can name without an import of it. Scala has more ways.
    let is_here = |name: &str| {
        let is_seen = |around: &&str| {
            declared.types.contains(around)
                || *around == package
                || stars.contains(around)
                || extension == "scala"
        };
        declared
            .types_of
            .get(name)
            .is_some_and(|all| all.iter().any(is_seen))
    };
    let is_nowhere = |chain: &str| {
        let first = chain.split('.').next().unwrap_or(chain);
        if made.contains(first) {
            return true;
        }
        if !is_type(first) {
            return declared.of_path(chain).is_some_and(|(_, is_made)| is_made);
        }
        // `import java.util.*` explains a name that does not look made.
        !explained.contains(first)
            && !is_here(first)
            && !is_of_java_lang(first)
            && (extension == "java" || !is_of_kotlin_or_scala(first))
            && (!from_outside || declared.looks_made(first))
    };
    let in_chain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
    let with_strings = strip::without_comments(text, extension);
    let lines = code.lines().zip(with_strings.lines()).zip(1..);
    let counts = |(code, all): (&str, &str)| {
        let start = code.trim_start();
        if start.is_empty() || start.starts_with("import ") || start.starts_with("package ") {
            return false;
        }
        is_all
            || code.split(|c| !in_chain(c)).any(is_nowhere)
            || names_in_strings(all).any(|name| declared.is_made_by_name(name))
            || COMPILES.iter().any(|word| all.contains(word))
    };
    lines
        .filter(|(line, _)| counts(*line))
        .map(|(_, no)| no)
        .collect()
}

fn is_type(word: &str) -> bool {
    word.starts_with(char::is_uppercase) && word.contains(|c: char| c.is_lowercase())
}
