//! Checks a snippet declares and never runs.
//!
//! `def test_open(): assert is_open()` is a complete Python program that
//! defines a function and exits zero. Every language here has one like it, and
//! each came back as `PASSED` with one check passed, whatever the assertion
//! said. Nothing the toolchain reports tells that apart from a pass, so it is
//! read from the text before anything is run.
//!
//! This reads layout and names, not a syntax tree. It is there for a check that
//! was written and forgotten, and a caller set on being told `PASSED` can
//! always assert nothing at all.

use axiom_proto::CtopReport;
use std::ops::Range;

/// The words that introduce a function, over every language evaluated here.
/// `void` covers the ones that lead with a return type, for the case that
/// matters: a check returns nothing.
const DECLARES: [&str; 6] = ["fn", "def", "function", "func", "fun", "void"];

/// The words a JavaScript function value is bound with.
const BINDS: [&str; 3] = ["const", "let", "var"];

struct Function<'a> {
    name: &'a str,
    at: usize,
    parameters: &'a str,
    /// From the name to the end of the body.
    extent: Range<usize>,
    /// Marked `#[test]`.
    is_marked: bool,
}

impl Function<'_> {
    /// Whether this is a check, and not a function under one. A snippet is
    /// often a function being changed followed by one assertion on it, and what
    /// that function itself asserts is part of the code. So a check takes no
    /// arguments, or is named as a test.
    fn is_check(&self, code: &str, assertions: &[&str]) -> bool {
        let shaped_like_one = matches!(self.parameters, "" | "void")
            || self.name.to_ascii_lowercase().starts_with("test");
        let body = &code[self.extent.clone()];
        shaped_like_one && assertions.iter().any(|token| body.contains(token))
    }
}

/// The first check in `program` that running it would not reach.
///
/// A function is reached when code that runs names it as a call or hands it to
/// something: code outside every function, or inside one that is reached.
/// `harness` says the program is run by Rust's test harness, which starts the
/// functions marked `#[test]` and leaves `main` alone.
pub(crate) fn unrun_check(
    program: &str,
    extension: &str,
    assertions: &[&str],
    harness: bool,
) -> Option<String> {
    let code = code_only(program, extension);
    let words = words(&code);
    let functions = functions(&code, &words, extension == "py");

    let runs_all = ["globals()", "pytest.main("]
        .iter()
        .any(|way| code.contains(way));
    let runs_methods = ["unittest.main(", "TestRunner("]
        .iter()
        .any(|way| code.contains(way));
    let starts = |f: &Function| {
        runs_all
            || (runs_methods && f.parameters.starts_with("self"))
            || if harness {
                f.is_marked
            } else {
                f.name == "main"
            }
    };

    let (mut reached, mut waiting): (Vec<_>, Vec<_>) = functions.iter().partition(|f| starts(f));
    loop {
        let (found, rest): (Vec<_>, Vec<_>) = waiting.iter().copied().partition(|f| {
            words.iter().any(|word| {
                word.text == f.name
                    && is_used(&code, word)
                    && !functions.iter().any(|declared| declared.at == word.at)
                    && !waiting.iter().any(|w| w.extent.contains(&word.at))
            })
        });
        waiting = rest;
        if found.is_empty() {
            break;
        }
        reached.extend(found);
    }
    waiting
        .iter()
        .find(|f| f.is_check(&code, assertions))
        .map(|f| f.name.to_string())
}

/// What a refusal says about a check nothing calls.
pub(crate) fn uncalled(check: &str) -> String {
    format!("{check} holds an assertion, and running the snippet would not reach it")
}

/// What a refusal says when a test runner started and ran nothing.
pub(crate) const NO_TEST_RAN: &str =
    "the snippet started a test runner, which reported that no test ran";

/// The refusal for a check that would not have run. Nothing is established, so
/// it is the same status as a toolchain that is not there.
pub(crate) fn refusal(mut report: CtopReport, actual: String) -> CtopReport {
    if let Some(failed) = report.failed_checks.first_mut() {
        failed.error_type = "CheckNotRun".to_string();
        failed.expected = Some("every check the snippet declares to run".to_string());
        failed.actual = Some(actual.clone());
        failed.hint = Some(
            "Defining a check does not run it. Call it at the end of the snippet, or remove it. \
             In a Rust snippet with #[test] functions those are what runs, and main does not."
                .to_string(),
        );
    }
    report.stderr = actual;
    report
}

struct Word<'a> {
    text: &'a str,
    at: usize,
}

impl Word<'_> {
    fn end(&self) -> usize {
        self.at + self.text.len()
    }
}

fn words(code: &str) -> Vec<Word<'_>> {
    let mut words = Vec::new();
    let mut rest = 0;
    let part_of_word = |c: char| c.is_alphanumeric() || c == '_';
    while let Some(from) = code[rest..].find(part_of_word) {
        let at = rest + from;
        rest = code[at..]
            .find(|c| !part_of_word(c))
            .map_or(code.len(), |len| at + len);
        words.push(Word {
            text: &code[at..rest],
            at,
        });
    }
    words
}

/// Called, or handed to something that may call it.
fn is_used(code: &str, word: &Word) -> bool {
    code[word.end()..]
        .trim_start()
        .starts_with(['(', ')', ',', ']', ';'])
}

fn functions<'a>(code: &'a str, words: &[Word<'a>], by_indent: bool) -> Vec<Function<'a>> {
    words
        .windows(2)
        .filter_map(|pair| {
            let (keyword, name) = (&pair[0], &pair[1]);
            let between = &code[keyword.end()..name.at];
            if between.is_empty() || !between.chars().all(|c| c == ' ' || c == '*') {
                return None;
            }
            let after = &code[name.end()..];
            let parameters = if DECLARES.contains(&keyword.text) {
                after.trim_start().strip_prefix('(')?
            } else if BINDS.contains(&keyword.text) {
                let value = after.trim_start().strip_prefix('=')?.trim_start();
                let value = value.strip_prefix("async").unwrap_or(value).trim_start();
                let of_function = value.strip_prefix("function").map(str::trim_start);
                let parameters = of_function.unwrap_or(value).strip_prefix('(')?;
                let is_arrow = || {
                    let (_, after) = parameters.split_once(')')?;
                    after.trim_start().strip_prefix("=>")
                };
                if of_function.is_none() {
                    is_arrow()?;
                }
                parameters
            } else {
                return None;
            };
            // What follows the bracket is the rest of the code, so its length
            // says where it starts.
            let opened = code.len() - parameters.len();
            let (parameters, _) = parameters.split_once(')')?;
            let parameters_end = opened + parameters.len() + 1;
            let end = if by_indent {
                end_by_indent(code, keyword.at)
            } else {
                end_by_brace(code, parameters_end)
            };
            Some(Function {
                name: name.text,
                at: name.at,
                parameters: parameters.trim(),
                extent: name.at..end,
                is_marked: is_marked_test(&code[..keyword.at]),
            })
        })
        .collect()
}

/// Whether the attributes that end `before` include `#[test]`.
fn is_marked_test(before: &str) -> bool {
    let mut lines = before.rsplit('\n');
    // On the declaration's own line, whatever follows the item before it.
    let own = lines
        .next()
        .and_then(|line| line.rsplit(['{', '}', ';']).next());
    own.is_some_and(|line| line.contains("#[test]"))
        || lines
            .map(str::trim)
            .take_while(|line| line.is_empty() || (line.starts_with("#[") && line.ends_with(']')))
            .any(|line| line.contains("#[test]"))
}

/// The end of the block that opens after `from`, or of the line when none does.
fn end_by_brace(code: &str, from: usize) -> usize {
    let mut depth = 0usize;
    for (i, c) in code[from..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth <= 1 => return from + i + 1,
            '}' => depth -= 1,
            // A declaration without a body, or an expression as one.
            ';' if depth == 0 => return from + i,
            '\n' if depth == 0 => {
                let next = code[from + i..].trim_start();
                if !next.starts_with('{') {
                    return from + i;
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// The end of the lines indented further than the one `at` is on.
fn end_by_indent(code: &str, at: usize) -> usize {
    let line_start = code[..at].rfind('\n').map_or(0, |i| i + 1);
    let indent = |line: &str| line.len() - line.trim_start().len();
    let outer = indent(&code[line_start..]);
    let mut end = line_start;
    for (i, line) in code[line_start..].split_inclusive('\n').enumerate() {
        if i > 0 && !line.trim().is_empty() && indent(line) <= outer {
            break;
        }
        end += line.len();
    }
    end
}

/// `program` with the contents of its comments and strings blanked, every byte
/// that is left at the offset it had.
fn code_only(program: &str, extension: &str) -> String {
    let python = extension == "py";
    let rust = extension == "rs";
    let mut code = String::with_capacity(program.len());
    let mut rest = program;
    while let Some(c) = rest.chars().next() {
        let raw_hashes = |after_r: &str| {
            let hashes = after_r.len() - after_r.trim_start_matches('#').len();
            after_r[hashes..].starts_with('"').then_some(hashes)
        };
        let until = |open: usize, close: &str| {
            rest[open..]
                .find(close)
                .map_or(rest.len(), |i| open + i + close.len())
        };
        let hidden = if (python && c == '#') || (!python && rest.starts_with("//")) {
            rest.find('\n').unwrap_or(rest.len())
        } else if !python && rest.starts_with("/*") {
            until(2, "*/")
        } else if let Some(triple) = ["\"\"\"", "'''"].iter().find(|t| rest.starts_with(**t)) {
            until(3, triple)
        } else if let Some(hashes) = (rust && c == 'r').then(|| raw_hashes(&rest[1..])).flatten() {
            until(hashes + 2, &format!("\"{}", "#".repeat(hashes)))
        } else if c == '`' {
            until(1, "`")
        } else if c == '"' || (c == '\'' && !rust) {
            quoted(rest, c, rust)
        } else if c == '\'' {
            // A character in Rust, where the same mark also starts a lifetime.
            let mut chars = rest.char_indices().skip(1);
            let escaped = chars.next().is_some_and(|(_, c)| c == '\\');
            match chars.nth(usize::from(escaped)) {
                Some((i, '\'')) => i + 1,
                _ => 0,
            }
        } else {
            0
        };
        if hidden == 0 {
            code.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        code.extend(
            rest[..hidden]
                .bytes()
                .map(|b| if b == b'\n' { '\n' } else { ' ' }),
        );
        rest = &rest[hidden..];
    }
    code
}

/// The length of the string that opens `text`. It ends with its line, closed or
/// not, except in Rust, where a string may run over several.
fn quoted(text: &str, quote: char, spans_lines: bool) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '\n' if !spans_lines => return i,
            c if c == quote => return i + 1,
            _ => {}
        }
    }
    text.len()
}
