//! The commands that a project gives, and the reports that its build writes about its tests: the
//! JUnit XML that Surefire and Gradle write by themselves, and pytest with `--junitxml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

/// What a shell makes of the command, so that quotes work and `mvn`, a script on Windows, starts.
#[cfg(windows)]
pub fn shell(command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut shell = Command::new("cmd");
    // Only the outer quotes are taken off, so those in the command stay what they are.
    shell.raw_arg(format!("/S /C \"{command}\""));
    shell
}

#[cfg(not(windows))]
pub fn shell(command: &str) -> Command {
    let mut shell = Command::new("sh");
    shell.args(["-c", command]);
    shell
}

/// What became of a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Became {
    Passed,
    Failed,
    Skipped,
}

/// One run of a test as a report has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Case {
    /// For pytest it is the module and may be empty.
    pub class: String,
    pub name: String,
    pub became: Became,
    /// What a failure says about itself.
    pub why: String,
}

/// The reports below a directory and when each was written.
///
/// Compared with this, and not with the time at which a run began: Surefire leaves the
/// reports of the last build, and a file system may be some milliseconds behind the clock.
pub struct Reports(BTreeMap<PathBuf, SystemTime>);

impl Reports {
    pub fn below(directory: &Path) -> Self {
        let mut found = BTreeMap::new();
        Self::collect(directory, &mut found);
        Self(found)
    }

    fn collect(directory: &Path, found: &mut BTreeMap<PathBuf, SystemTime>) {
        for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            // This does not follow a link.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && name != ".git" && name != "node_modules" {
                Self::collect(&path, found);
            } else if kind.is_file()
                && path.extension().is_some_and(|extension| extension == "xml")
                && let Ok(written) = entry.metadata().and_then(|meta| meta.modified())
            {
                found.insert(path, written);
            }
        }
    }

    /// The tests in the reports written since.
    pub fn since(&self, directory: &Path) -> Vec<Case> {
        let mut cases = Vec::new();
        for (path, written) in &Self::below(directory).0 {
            if self.0.get(path) == Some(written) {
                continue;
            }
            let text = std::fs::read(path).unwrap_or_default();
            let of_file = path.file_stem().unwrap_or_default().to_string_lossy();
            let of_file = of_file.strip_prefix("TEST-").unwrap_or_default();
            cases.extend(cases_in(&String::from_utf8_lossy(&text), of_file));
        }
        cases
    }
}

/// The tests in a report. `of_file` is the class for those that name none.
pub fn cases_in(report: &str, of_file: &str) -> Vec<Case> {
    // What a test printed stands in here as it is, and a test may print a report.
    let mut text = String::new();
    for (n, part) in report.split("<![CDATA[").enumerate() {
        let after = part.split_once("]]>").map_or("", |(_, after)| after);
        text.push_str(if n == 0 { part } else { after });
    }
    let mut cases = Vec::new();
    for test in text.split("<testcase").skip(1) {
        let test = test.split("</testcase>").next().unwrap_or(test);
        let (attributes, inside) = attributes(test);
        let of = |all: &[(&str, String)], name: &str| {
            let found = all.iter().find(|(key, _)| *key == name);
            found.map(|(_, value)| value.clone()).unwrap_or_default()
        };
        let element = |name: &str| {
            inside
                .split_once(name)
                .map(|(_, rest)| self::attributes(rest).0)
        };
        let failure = element("<failure").or_else(|| element("<error"));
        let became = match &failure {
            Some(_) => Became::Failed,
            None if inside.contains("<skipped") => Became::Skipped,
            None => Became::Passed,
        };
        let class = of(&attributes, "classname");
        let why = failure.unwrap_or_default();
        let why = [of(&why, "type"), of(&why, "message")];
        let why: Vec<&str> = why
            .iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        cases.push(Case {
            class: if class.is_empty() {
                of_file.to_string()
            } else {
                class
            },
            name: without_the_run(&of(&attributes, "name")).to_string(),
            became,
            why: why.join(": "),
        });
    }
    cases
}

/// `opens(int)[1]` and `opens(int)[2]` are two runs of one test, and so are `test_opens[1]`
/// and `test_opens[2]`. A title that ends in brackets has a space before them.
fn without_the_run(name: &str) -> &str {
    match name.strip_suffix(']').and_then(|name| name.split_once('[')) {
        Some((test, _)) if !test.is_empty() && !test.ends_with(' ') => test,
        _ => name,
    }
}

/// The attributes of the tag that this is the rest of, and what is inside of the element.
fn attributes(mut rest: &str) -> (Vec<(&str, String)>, &str) {
    let mut found = Vec::new();
    loop {
        rest = rest.trim_start();
        // A value may have a `>` in it, so the first one is not always the end of the tag.
        let end = rest.find(['=', '>']).unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        let Some(value) = after.strip_prefix('=') else {
            let inside = after.get(1..).filter(|_| !name.trim_end().ends_with('/'));
            return (found, inside.unwrap_or_default());
        };
        let value = value.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        let Some((value, after)) = quote.and_then(|quote| value[1..].split_once(quote)) else {
            return (found, "");
        };
        found.push((name.trim_end(), unescape(value)));
        rest = after;
    }
}

fn unescape(value: &str) -> String {
    let mut parts = value.split('&');
    let mut text = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let (name, after) = part.split_once(';').unwrap_or((part, ""));
        let number = |digits: &str| match digits.strip_prefix('x') {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => digits.parse().ok(),
        };
        let meant = match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name
                .strip_prefix('#')
                .and_then(number)
                .and_then(char::from_u32),
        };
        match meant {
            Some(meant) => {
                text.push(meant);
                text.push_str(after);
            }
            None => {
                text.push('&');
                text.push_str(part);
            }
        }
    }
    text
}
