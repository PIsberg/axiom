//! Whether a test looks at what the build wrote.
//!
//! What is compiled here is not written to `target`, so a test that reads its classes there reads
//! the old ones. Many tests have the word in them and read nothing: they make up a project in a
//! directory for temporary files, or ask whether the name is ignored.

/// What makes a path of a string.
const MAKES_A_PATH: [&str; 5] = ["File", "Path", "Path.of", "Paths.get", "getPath"];
/// What is told the rest of a path, or looks for a part in one. Where that path starts is said by
/// somebody else, who is asked with `SAYS_WHERE`.
const HAS_ITS_OWN: [&str; 7] = [
    "contains",
    "endsWith",
    "indexOf",
    "replace",
    "resolve",
    "resolveSibling",
    "startsWith",
];
/// What a test gets a directory of the project from.
const SAYS_WHERE: [&str; 8] = [
    "user.dir",
    "basedir",
    "maven.multiModuleProjectDirectory",
    "Path.of(\"\"",
    "Path.of(\".\"",
    "Paths.get(\"\"",
    "Paths.get(\".\"",
    "File(\".\"",
];

/// Whether this source can read a directory `target` of the project. In doubt it does.
pub(crate) fn is_read_by(text: &str) -> bool {
    let knows_where = SAYS_WHERE.iter().any(|one| text.contains(one));
    text.lines()
        .filter(|line| line.contains("target"))
        .any(|line| {
            let line = line.trim();
            let is_comment = ["//", "/*", "*"].iter().any(|mark| line.starts_with(mark));
            !is_comment && in_line(line, knows_where)
        })
}

fn in_line(line: &str, knows_where: bool) -> bool {
    let mut from = 0;
    // A line of a text block has no quote around it.
    if !line.contains('"') {
        return knows_where && line.contains("target/");
    }
    while let Some(open) = line[from..].find('"').map(|at| from + at) {
        let text = &line[open + 1..];
        let mut is_escaped = false;
        let end = text.bytes().position(|byte| {
            let ends = byte == b'"' && !is_escaped;
            is_escaped = byte == b'\\' && !is_escaped;
            ends
        });
        // What is not closed here goes on in the next line.
        let text = &text[..end.unwrap_or(text.len())];
        let before = line[from..open].trim();
        from = (open + text.len() + 2).min(line.len());
        let mut parts = text.split(['/', '\\']).filter(|part| !part.is_empty());
        if !parts.clone().any(|part| part == "target") {
            continue;
        }
        let is_call_of = |names: &[&str]| {
            let call = before.strip_suffix('(').unwrap_or("");
            names.iter().any(|name| {
                let rest = call.strip_suffix(name);
                rest.is_some_and(|rest| !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
            })
        };
        // One name alone can be anything, and a path that stands for itself is one.
        let is_path = parts.nth(1).is_some() || is_call_of(&MAKES_A_PATH);
        if knows_where || (is_path && !is_call_of(&HAS_ITS_OWN)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::is_read_by;

    #[test]
    fn a_path_into_target_is_read() {
        for line in [
            "new java.io.File(\"target/classes\").list();",
            "Files.list(Path.of(\"target\", \"classes\"));",
            "Path classes = Paths.get(\"target\");",
            "new ClassFileImporter().importPath(\"../core/target/classes\");",
            "run(\"java\", \"-cp\", \"target\\\\classes\");",
            "Path.of(\"\").toAbsolutePath().resolve(\"target\");",
            "new File(System.getProperty(\"user.dir\"), \"target\");",
            "Path dir = Path.of(\"\");\n  return dir.resolve(\"target\").resolve(\"classes\");",
        ] {
            assert!(is_read_by(line), "{line}");
        }
    }

    #[test]
    fn the_word_alone_is_not() {
        for line in [
            "// there is no core/target/classes",
            " * {@code \"target/classes\"} is not read",
            "Files.createDirectories(repo.resolve(\"target/classes\"));",
            "assertTrue(m.isIgnored(\"target\", true));",
            "assertEquals(\"orders\", a.get(\"target\"));",
            "Set.of(\"build\", \"target\");",
            "String target = \"a/b\"; use(target);",
            "x(\"targets/a\");",
        ] {
            assert!(!is_read_by(line), "{line}");
        }
    }
}
