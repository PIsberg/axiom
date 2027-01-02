//! Which code for tests of the JVM opens a file of the project by its path.
//!
//! Maven and Gradle start a test in the directory of its module. So a path in a string that stands
//! for itself leads into the tree: `Path.of("src/main/java")`. One that is told to something else
//! leads wherever that is: `dir.resolve("src/main/java")` is a project that a test makes up, and
//! where `dir` is a directory of this tree somebody asked for that first, which `WHERE_IT_IS` and
//! `WHERE_IT_STARTS` in `affected` see. `target/classes` is made from the sources, so it leads to
//! those.

use crate::{AstIndex, strip};
use rayon::prelude::*;
use std::collections::BTreeSet;

/// What makes a path of its strings. `new File("..", "core")` is one path.
const MAKES_A_PATH: [&str; 5] = ["File", "Path", "Path.of", "Paths.get", "getPath"];
/// What is told the rest of a path, or looks for a part in one.
const HAS_ITS_OWN: [&str; 7] = [
    "contains",
    "endsWith",
    "indexOf",
    "replace",
    "resolve",
    "resolveSibling",
    "startsWith",
];

impl AstIndex {
    /// The symbols in files for tests of the JVM that open one of these files, or a directory that
    /// it is in.
    pub(crate) fn symbols_that_open(&self, files: &[&str]) -> BTreeSet<String> {
        if files.is_empty() {
            return BTreeSet::new();
        }
        let texts = self.zoekt_index.read().unwrap();
        let of_file = |test: String| {
            let content = texts.text_of(&test)?;
            let starts = starts_of(&test);
            let opens = |line: &str| {
                let mut paths = paths_in(line).into_iter();
                paths.any(|path| starts.iter().any(|start| leads_to(start, &path, files)))
            };
            // To take the comments out takes longer than to look for a string.
            if !content.lines().any(opens) {
                return None;
            }
            let code = strip::without_comments(content, Self::extension_of(&test));
            let lines = code.lines().zip(1..).filter(|(line, _)| opens(line));
            let lines: Vec<usize> = lines.map(|(_, no)| no).collect();
            (!lines.is_empty()).then(|| Self::symbols_on_lines(&test, content, &lines))
        };
        let mut tests = self.files();
        tests.retain(|file| {
            Self::JVM.contains(&Self::extension_of(file)) && Self::is_test_path_or_file(file)
        });
        tests
            .into_par_iter()
            .filter_map(of_file)
            .flatten()
            .collect()
    }
}

/// The directories that a test can be started in: that of its module, which is the one that has
/// `src` in it, and the root. Without a `src` it is any that the file is in.
fn starts_of(test: &str) -> BTreeSet<&str> {
    let above = test.match_indices('/').map(|(at, _)| &test[..at]);
    let has_src = |dir: &&str| {
        test[dir.len()..]
            .trim_start_matches('/')
            .starts_with("src/")
    };
    let mut starts: BTreeSet<&str> = above.clone().filter(has_src).collect();
    if starts.is_empty() && !test.starts_with("src/") {
        starts.extend(above);
    }
    starts.insert("");
    starts
}

/// The paths that the strings of a line are, where they stand for themselves.
fn paths_in(line: &str) -> Vec<String> {
    /// What becomes of a string.
    #[derive(Clone, Copy)]
    enum Is {
        APath,
        PartOfOne,
        ByItself,
        NoPath,
    }
    let mut found: Vec<String> = Vec::new();
    let mut last = (usize::MAX, Is::NoPath);
    let mut from = 0;
    while let Some(open) = line[from..].find('"').map(|at| from + at) {
        let Some(len) = end_of_string(&line[open + 1..]) else {
            break;
        };
        let (text, past) = (&line[open + 1..open + 1 + len], open + len + 2);
        let before = line[from..open].trim();
        let is = match before {
            "," if last.0 == from => match last.1 {
                Is::APath | Is::PartOfOne => Is::PartOfOne,
                other => other,
            },
            _ if before.ends_with(',') || before.ends_with('+') => Is::NoPath,
            _ => match before.strip_suffix('(') {
                Some(call) if is_call_of(call, &MAKES_A_PATH) => Is::APath,
                Some(call) if is_call_of(call, &HAS_ITS_OWN) => Is::NoPath,
                _ => Is::ByItself,
            },
        };
        match is {
            Is::APath => found.push(text.to_string()),
            Is::PartOfOne => {
                if let Some(path) = found.last_mut() {
                    path.push('/');
                    path.push_str(text);
                }
            }
            // One name alone can be anything.
            Is::ByItself if text.trim_matches('/').contains('/') => found.push(text.to_string()),
            Is::ByItself | Is::NoPath => {}
        }
        last = (past, is);
        from = past;
    }
    found
}

/// How long a string is, up to the quote that ends it.
fn end_of_string(text: &str) -> Option<usize> {
    let mut is_escaped = false;
    text.bytes().position(|byte| {
        let ends = byte == b'"' && !is_escaped;
        is_escaped = byte == b'\\' && !is_escaped;
        ends
    })
}

fn is_call_of(before: &str, names: &[&str]) -> bool {
    let of_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$');
    let call = &before[before.trim_end_matches(of_name).len()..];
    names.iter().any(|name| {
        call.strip_suffix(name)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
}

/// Whether a path that starts in this directory is one of these files, or a directory with one of
/// them in it. What leads nowhere, `.`, is for `WHERE_IT_STARTS`, which knows what goes on there.
fn leads_to(start: &str, path: &str, files: &[&str]) -> bool {
    if path.starts_with('/') || path.contains(':') {
        return false;
    }
    let mut parts: Vec<&str> = start.split('/').filter(|part| !part.is_empty()).collect();
    let mut is_somewhere = false;
    for part in path.split('/').filter(|part| !matches!(*part, "" | ".")) {
        is_somewhere = true;
        match part {
            ".." if parts.pop().is_none() => return false,
            ".." => {}
            part => parts.push(part),
        }
    }
    if let Some((sources, of_package)) = sources_of(&parts) {
        // Kotlin and Scala can leave directories of a package out.
        let is_exact = |file: &str| !file.ends_with(".kt") && !file.ends_with(".scala");
        return files.iter().any(|file| {
            let in_set = file.strip_prefix(sources.as_str());
            in_set.is_some_and(|rest| {
                let below = &rest[rest.find('/').unwrap_or(rest.len())..];
                let on = below.strip_prefix(of_package.as_str());
                of_package.is_empty()
                    || !is_exact(file)
                    || on.is_some_and(|on| on.is_empty() || on.starts_with(['/', '.']))
            })
        });
    }
    let to = parts.join("/");
    is_somewhere
        && files.iter().any(|file| {
            let rest = file.strip_prefix(to.as_str());
            rest.is_some_and(|rest| to.is_empty() || rest.is_empty() || rest.starts_with('/'))
        })
}

/// What a path to class files is made from: where the sources of the module are, and the package
/// or the class in them, `/p/Gate`, where the path has one.
fn sources_of(path: &[&str]) -> Option<(String, String)> {
    let at = |pair: &[&str]| {
        matches!(
            pair,
            ["target", "classes" | "test-classes"] | ["build", "classes"]
        )
    };
    let at = path.windows(2).position(at)?;
    let set = if path[at + 1] == "test-classes" {
        "test"
    } else {
        "main"
    };
    let mut below = path[at + 2..].iter().copied();
    // Gradle has a directory for the language and one for the source set.
    let set = match path[at] {
        "build" => below.by_ref().nth(1),
        _ => Some(set),
    };
    let module = path[..at].iter().copied().chain(["src"]).chain(set);
    let sources: Vec<&str> = module.collect();
    let of_package = below.fold(String::new(), |all, part| all + "/" + part);
    let of_package = of_package.trim_end_matches(".class");
    let of_package = of_package.split('$').next().unwrap_or_default();
    Some((sources.join("/") + "/", of_package.to_string()))
}
