//! What a class file says to the source that uses it.
//!
//! A compiler reads the declarations of another class and never its code, so a class whose
//! declarations are the same leaves everybody else as they were compiled. This reads them, and
//! every word that a class has in it, which is what can be said about who uses what.

use std::collections::{BTreeMap, BTreeSet};

/// A type as others see it.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct ClassFile {
    /// `p/Outer$Inner`
    pub name: String,
    pub parent: String,
    pub interfaces: Vec<String>,
    /// The file it was compiled from, without a directory.
    pub source: Option<String>,
    pub major: u16,
    pub is_preview: bool,
    /// All that is said of the type and not of one member. Whoever names the type can tell.
    pub head: BTreeSet<String>,
    /// The declarations by their name. Not the private ones, and none that the compiler made.
    pub members: BTreeMap<String, BTreeSet<String>>,
    /// Declared in a method, where nobody else can name it.
    pub is_local: bool,
    /// Every word in it: of names, of descriptors, of texts.
    pub words: BTreeSet<String>,
    /// Which of the optional tables there are, as the options of a compiler decide that.
    pub has: BTreeSet<&'static str>,
}

const PRIVATE: u16 = 0x0002;
const SYNTHETIC: u16 = 0x1000;
const INTERFACE: u16 = 0x0200;
const ABSTRACT: u16 = 0x0400;
const ANNOTATION: u16 = 0x2000;
const ENUM: u16 = 0x4000;

/// Of a method: `synchronized`, `native` and `strictfp`, which are between it and its body.
const OF_THE_BODY: u16 = 0x0020 | 0x0100 | 0x0800;
/// Of a field: `volatile` and `transient`.
const OF_THE_FIELD: u16 = 0x0040 | 0x0080;

enum Constant {
    Text(String),
    /// A class, a string, a module or a package, by where its text is.
    Name(u16),
    Number(Vec<u8>),
    Other,
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.rest.split_at_checked(n)?;
        self.rest = rest;
        Some(taken)
    }

    fn one(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn two(&mut self) -> Option<u16> {
        self.take(2)?.try_into().ok().map(u16::from_be_bytes)
    }

    fn four(&mut self) -> Option<u32> {
        self.take(4)?.try_into().ok().map(u32::from_be_bytes)
    }
}

struct Pool(Vec<Constant>);

impl Pool {
    fn read(from: &mut Reader) -> Option<Self> {
        let count = from.two()?;
        let mut all = vec![Constant::Other];
        while all.len() < count as usize {
            let tag = from.one()?;
            let constant = match tag {
                1 => {
                    let length = from.two()?;
                    let bytes = from.take(length as usize)?;
                    Constant::Text(String::from_utf8_lossy(bytes).into_owned())
                }
                3 | 4 => Constant::Number(from.take(4)?.to_vec()),
                5 | 6 => Constant::Number(from.take(8)?.to_vec()),
                7 | 8 | 16 | 19 | 20 => Constant::Name(from.two()?),
                9..=12 | 17 | 18 => {
                    from.take(4)?;
                    Constant::Other
                }
                15 => {
                    from.take(3)?;
                    Constant::Other
                }
                _ => return None,
            };
            all.push(constant);
            // These two have two places.
            if matches!(tag, 5 | 6) {
                all.push(Constant::Other);
            }
        }
        Some(Self(all))
    }

    fn text(&self, at: u16) -> Option<&str> {
        match self.0.get(at as usize)? {
            Constant::Text(text) => Some(text),
            _ => None,
        }
    }

    fn name(&self, at: u16) -> Option<&str> {
        match self.0.get(at as usize)? {
            Constant::Name(at) => self.text(*at),
            _ => None,
        }
    }

    /// A value as a text that is another one for another value.
    fn value(&self, at: u16) -> Option<String> {
        Some(match self.0.get(at as usize)? {
            Constant::Text(text) => format!("{text:?}"),
            Constant::Name(at) => format!("{:?}", self.text(*at)?),
            Constant::Number(bytes) => format!("{bytes:?}"),
            Constant::Other => return None,
        })
    }

    fn names(&self, from: &mut Reader) -> Option<Vec<String>> {
        let count = from.two()?;
        let mut names = Vec::new();
        for _ in 0..count {
            names.push(self.name(from.two()?)?.to_string());
        }
        Some(names)
    }

    /// An annotation, with what it says.
    fn annotation(&self, from: &mut Reader, depth: usize) -> Option<String> {
        let mut said = self.text(from.two()?)?.to_string();
        for _ in 0..from.two()? {
            let name = self.text(from.two()?)?.to_string();
            said += &format!(" {name}={}", self.element(from, depth + 1)?);
        }
        Some(said)
    }

    fn element(&self, from: &mut Reader, depth: usize) -> Option<String> {
        // One that is in itself for ever is none that a compiler made.
        if depth > 32 {
            return None;
        }
        Some(match from.one()? {
            b'e' => format!("{}.{}", self.text(from.two()?)?, self.text(from.two()?)?),
            b'@' => format!("({})", self.annotation(from, depth)?),
            b'[' => {
                let count = from.two()?;
                let all: Option<Vec<String>> =
                    (0..count).map(|_| self.element(from, depth + 1)).collect();
                format!("[{}]", all?.join(", "))
            }
            _ => self.value(from.two()?)?,
        })
    }
}

/// The attributes at this place, by their names.
fn attributes<'a>(from: &mut Reader<'a>, pool: &Pool) -> Option<Vec<(String, Reader<'a>)>> {
    let count = from.two()?;
    let mut all = Vec::new();
    for _ in 0..count {
        let name = pool.text(from.two()?)?.to_string();
        let length = from.four()?;
        let rest = from.take(length as usize)?;
        all.push((name, Reader { rest }));
    }
    Some(all)
}

impl ClassFile {
    /// None for what is no class file, or one that is newer than what is known here.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let mut from = Reader { rest: bytes };
        if from.four()? != 0xcafe_babe {
            return None;
        }
        let mut found = Self {
            is_preview: from.two()? == 0xffff,
            major: from.two()?,
            ..Self::default()
        };
        let pool = Pool::read(&mut from)?;
        for constant in &pool.0 {
            if let Constant::Text(text) = constant {
                words_of(text, &mut found.words);
            }
        }
        let mut flags = from.two()?;
        found.name = pool.name(from.two()?)?.to_string();
        // Only java.lang.Object and a module have none.
        found.parent = pool.name(from.two()?).unwrap_or_default().to_string();
        found.interfaces = pool.names(&mut from)?;

        for is_method in [false, true] {
            for _ in 0..from.two()? {
                found.member(&mut from, &pool, is_method, flags)?;
            }
        }
        // A newer compiler writes the parts of a record there without being told.
        if found.parent == "java/lang/Record" {
            found.has.remove("parameters");
        }
        for (name, mut of) in attributes(&mut from, &pool)? {
            match name.as_str() {
                "SourceFile" => found.source = Some(pool.text(of.two()?)?.to_string()),
                "Signature" => {
                    found.say("signature", pool.text(of.two()?)?);
                }
                "EnclosingMethod" => found.is_local = true,
                "PermittedSubclasses" => {
                    let names = pool.names(&mut of)?;
                    found.say("permits", &names.join(" "));
                }
                "Record" => {
                    for at in 0..of.two()? {
                        let (name, kind) = (pool.text(of.two()?)?, pool.text(of.two()?)?);
                        found.say("record", &format!("{at} {name} {kind}"));
                        attributes(&mut of, &pool)?;
                    }
                }
                // What a nested type was declared as is only here, `private` and `static` too.
                "InnerClasses" => {
                    for _ in 0..of.two()? {
                        let inner = pool.name(of.two()?)?;
                        let (_, named, declared) = (of.two()?, of.two()?, of.two()?);
                        if inner == found.name {
                            flags = declared;
                            found.is_local |= named == 0;
                        }
                    }
                }
                // How an annotation can be used is in the annotations that it has.
                "RuntimeVisibleAnnotations" if flags & ANNOTATION != 0 => {
                    for _ in 0..of.two()? {
                        let said = pool.annotation(&mut of, 0)?;
                        found.say("annotation", &said);
                    }
                }
                _ => {}
            }
        }
        // 0x20 is a remnant that every class has.
        found.say("flags", &format!("{:x}", flags & !0x0020 & !SYNTHETIC));
        let parent = found.parent.clone();
        found.say("extends", &parent);
        let interfaces = found.interfaces.join(" ");
        found.say("implements", &interfaces);
        Some(found)
    }

    fn say(&mut self, what: &str, said: &str) {
        self.head.insert(format!("{what} {said}"));
    }

    fn member(&mut self, from: &mut Reader, pool: &Pool, is_method: bool, of: u16) -> Option<()> {
        let flags = from.two()?;
        let name = pool.text(from.two()?)?.to_string();
        let kind = pool.text(from.two()?)?.to_string();
        let is_seen = flags & (PRIVATE | SYNTHETIC) == 0 && name != "<clinit>";
        let of_no_interest = match is_method {
            true => OF_THE_BODY,
            false => OF_THE_FIELD,
        };
        let mut said = format!("{:x} {kind}", flags & !of_no_interest);
        for (attribute, mut of) in attributes(from, pool)? {
            match attribute.as_str() {
                "Signature" => said += &format!(" {}", pool.text(of.two()?)?),
                "Exceptions" => said += &format!(" throws {}", pool.names(&mut of)?.join(" ")),
                // It is in the code of whoever uses it.
                "ConstantValue" => said += &format!(" = {}", pool.value(of.two()?)?),
                "AnnotationDefault" => said += &format!(" default {}", pool.element(&mut of, 0)?),
                // It is there for what the compiler added as well, which has a flag then.
                "MethodParameters" => {
                    for _ in 0..of.one()? {
                        let (_, flags) = (of.two()?, of.two()?);
                        if flags & 0x9000 == 0 {
                            self.has.insert("parameters");
                        }
                    }
                }
                "Code" => {
                    of.take(4)?;
                    let length = of.four()?;
                    of.take(length as usize)?;
                    let handlers = of.two()?;
                    of.take(8 * handlers as usize)?;
                    for (table, _) in attributes(&mut of, pool)? {
                        match table.as_str() {
                            "LineNumberTable" => drop(self.has.insert("lines")),
                            "LocalVariableTable" => drop(self.has.insert("vars")),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        if !is_seen {
            return Some(());
        }
        // Another one of these is for everybody who uses the type at all: a `switch` has them
        // all, and so has whoever implements it, with a lambda too.
        if (flags & ENUM != 0 && !is_method)
            || (is_method && of & INTERFACE != 0 && flags & ABSTRACT != 0)
        {
            self.say("has", &format!("{name} {kind}"));
        }
        self.members.entry(name).or_default().insert(said);
        Some(())
    }

    /// The name that source has for it.
    pub fn simple_name(&self) -> &str {
        let name = self.name.rsplit('/').next().unwrap_or(&self.name);
        name.rsplit('$').next().unwrap_or(name)
    }
}

/// The words in a text, where a `$` is in a word and between two as well.
pub(crate) fn words_of(text: &str, into: &mut BTreeSet<String>) {
    let is_in_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    for word in text
        .split(|c| !is_in_word(c))
        .filter(|word| !word.is_empty())
    {
        if word.contains('$') {
            let parts = word.split('$').filter(|part| !part.is_empty());
            into.extend(parts.map(str::to_string));
        }
        // `LGate` in a descriptor is `Gate` of no package, with a number in front `ILGate`.
        let type_of_none = word.trim_start_matches(|c| "BCDFIJSZV".contains(c));
        if let Some(name) = type_of_none
            .strip_prefix('L')
            .filter(|name| !name.is_empty())
        {
            into.insert(name.to_string());
        }
        if !into.contains(word) {
            into.insert(word.to_string());
        }
    }
}

/// The packages that a source names, in an import or in front of a type. `is_own` is for the one
/// that it is in.
pub(crate) fn packages_in(text: &str, is_own: bool) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let is_type = |part: &str| {
        let mut all = part.chars();
        all.next().is_some_and(char::is_uppercase) && all.any(char::is_lowercase)
    };
    let mut in_comment = false;
    for line in text.lines() {
        let line = line.trim();
        let was_in_comment = in_comment;
        if line.starts_with("/*") || in_comment {
            in_comment = !line.contains("*/");
        }
        if was_in_comment || line.starts_with("//") || line.starts_with("/*") {
            continue;
        }
        if let Some(name) = line.strip_prefix("package ") {
            if is_own {
                found.insert(name.trim_end_matches(';').trim().to_string());
            }
            continue;
        }
        let imported = line.strip_prefix("import ");
        let line = match imported {
            Some(name) => name.trim_start().trim_start_matches("static ").trim(),
            None => line,
        };
        // What is between quotes is no name, nor what is behind the code.
        let line: String = line.split('"').step_by(2).collect::<Vec<_>>().join(" ");
        let line = line.split("//").next().unwrap_or("");
        let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '*');
        for name in line.split(|c: char| !is_part(c)) {
            let parts: Vec<&str> = name.split('.').collect();
            let types = |part: &&str| match imported {
                Some(_) => **part == *"*" || part.starts_with(char::is_uppercase),
                None => is_type(part),
            };
            let end = parts.iter().position(types);
            // `a.B` can be a field of a field, and a package of one part is rare.
            let end = match imported {
                Some(_) => end.or(Some(parts.len() - 1)),
                None => end.filter(|end| *end > 1 && parts[0] != "this"),
            };
            if let Some(end) = end.filter(|end| *end > 0) {
                found.insert(parts[..end].join("."));
            }
            if imported.is_some() {
                break;
            }
        }
    }
    found.retain(|name| !name.starts_with("java.") && !name.starts_with("jdk."));
    found
}

/// The annotations in the source of Java, by the last part of their names. What a comment or a
/// string has is none.
pub(crate) fn annotations_in(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find(['/', '"', '\'', '@']) {
        let from = &rest[at..];
        let after = |open: usize, close: &str| {
            let inside = &from[open..];
            inside
                .find(close)
                .map_or("", |end| &inside[end + close.len()..])
        };
        rest = if from.starts_with("//") {
            after(2, "\n")
        } else if from.starts_with("/*") {
            after(2, "*/")
        } else if let Some(inside) = from.strip_prefix("\"\"\"") {
            behind_quoted(inside, "\"\"\"")
        } else if from.starts_with(['"', '\'']) {
            behind_quoted(&from[1..], &from[..1])
        } else if let Some(name) = from.strip_prefix('@') {
            let name = name.trim_start();
            let is_in_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.');
            let end = name.find(|c| !is_in_name(c)).unwrap_or(name.len());
            let last = name[..end].rsplit('.').next().unwrap_or("");
            if !last.is_empty() && last != "interface" {
                found.insert(last.to_string());
            }
            &name[end..]
        } else {
            &from[1..]
        };
    }
    found
}

/// What comes behind the mark that closes a literal.
fn behind_quoted<'a>(inside: &'a str, mark: &str) -> &'a str {
    let mut rest = inside;
    while let Some(at) = rest.find(['\\', '"', '\'']) {
        let from = &rest[at..];
        if let Some(behind) = from.strip_prefix(mark) {
            return behind;
        }
        let mut chars = from.chars();
        if chars.next() == Some('\\') {
            chars.next();
        }
        rest = chars.as_str();
    }
    ""
}

/// What is not as it was for those who use a type.
#[derive(Debug, Default)]
pub(crate) struct Difference {
    /// The type and all that is below it, by the names that source has for them.
    pub types: BTreeSet<String>,
    /// The members that are others now. None when it is the type itself.
    pub names: Option<BTreeSet<String>>,
}

impl Difference {
    /// None when nobody else can tell one from the other.
    pub fn between(was: Option<&ClassFile>, is: Option<&ClassFile>) -> Option<Self> {
        let one = is.or(was)?;
        if one.is_local {
            return None;
        }
        let types = BTreeSet::from([one.simple_name().to_string()]);
        let whole = Some(Self {
            types: types.clone(),
            names: None,
        });
        let (Some(was), Some(is)) = (was, is) else {
            return whole;
        };
        if was.head != is.head {
            return whole;
        }
        let mut names = BTreeSet::new();
        for name in was.members.keys().chain(is.members.keys()) {
            if was.members.get(name) != is.members.get(name) {
                // Nobody writes that one, but the name of the type.
                names.insert(match name.as_str() {
                    "<init>" => one.simple_name().to_string(),
                    name => name.to_string(),
                });
            }
        }
        (!names.is_empty()).then_some(Self {
            types,
            names: Some(names),
        })
    }

    /// Whether source with these words can have been compiled to something else by it.
    pub fn is_for(&self, words: &BTreeSet<String>) -> bool {
        let has = |names: &BTreeSet<String>| names.iter().any(|name| words.contains(name));
        has(&self.types) && self.names.as_ref().is_none_or(has)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(found: &BTreeSet<String>) -> Vec<&str> {
        found.iter().map(String::as_str).collect()
    }

    #[test]
    fn the_packages_a_source_names() {
        let text = r#"package shop.price;
import java.util.List;
import static org.junit.Assert.assertEquals;
import com.acme.*;
import com.acme.tool.Gate.Inner;
/* import in.a.comment.Thing; */
/*
 * uses in.a.comment.Thing
 */
// in.a.comment.Thing
class Price {
    String said = "in.a.string.Thing"; // in.a.comment.Thing
    org.slf4j.Logger log = org.slf4j.LoggerFactory.getLogger(Price.class);
    int n = this.other.field.Thing + a.B;
}
"#;
        let named = packages_in(text, false);
        let expected = ["com.acme", "com.acme.tool", "org.junit", "org.slf4j"];
        assert_eq!(of(&named), expected);
        assert!(packages_in(text, true).contains("shop.price"));
    }

    #[test]
    fn the_annotations_of_a_source() {
        let text = r#"
@org.junit.jupiter.api.Test @Tag("@Slow \" @Fast")
@ Spaced
/* @InAComment */ // @InAnother
@interface Mine {}
char c = '"'; @Behind String s = """
  @InABlock "quoted" @InIt
  """;
@Last"#;
        let found = annotations_in(text);
        assert_eq!(of(&found), ["Behind", "Last", "Spaced", "Tag", "Test"]);
    }
}
