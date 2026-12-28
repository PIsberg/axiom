//! A run of a project's own tests, by whatever command it has, and which of them failed.
//!
//! Two things say which: the output of cargo, and the JUnit XML that Surefire and Gradle
//! write by themselves and pytest writes with `--junitxml`. A command that fails and says it
//! in neither way has not told us that no test failed.

use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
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

/// A test that failed, by the name that the run gave it.
#[derive(Clone, Debug, PartialEq)]
pub struct Failed {
    /// What a report has as the class, which for pytest is the module and may be empty.
    /// Cargo's output has none.
    pub class: Option<String>,
    pub name: String,
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.class.as_deref() {
            Some(class) if !class.is_empty() => write!(f, "{class}::{}", self.name),
            _ => f.write_str(&self.name),
        }
    }
}

impl Failed {
    /// The indexed tests that this can be.
    ///
    /// With a class it is looked for as class and name first. Where the index has no such
    /// test, a method that is inherited for one, it is every test of that name: to accuse the
    /// graph on a name that several share would be a confident wrong answer.
    pub fn among<'a>(&self, tests: impl Iterator<Item = &'a String> + Clone) -> Vec<&'a String> {
        // The index has `opens` for what Surefire calls `opens(int)`.
        let plain = self.name.split('(').next().unwrap_or_default();
        let names = [self.name.as_str(), plain.trim_end()];
        if let Some(class) = &self.class {
            for name in names {
                let full = [dotted(class), dotted(name)].join(".");
                let full = full.trim_matches('.');
                let is_it = |key: &&String| {
                    let key = dotted(key);
                    key.strip_suffix(full)
                        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
                };
                // A module that cannot be imported and a class that cannot be set up are
                // reported by their own name, and every test in them has failed.
                let is_in = |key: &&String| dotted(key).starts_with(&format!("{full}."));
                let is_it: Vec<&String> = tests.clone().filter(is_it).collect();
                let found = match is_it.is_empty() && !full.is_empty() {
                    true => tests.clone().filter(is_in).collect(),
                    false => is_it,
                };
                if !found.is_empty() {
                    return found;
                }
            }
        }
        let has_name = |key: &&String| {
            let last = key.rsplit([':', '#', '.']).next();
            names.iter().any(|name| {
                last == Some(name) || key.rsplit_once("::").is_some_and(|(_, last)| last == *name)
            })
        };
        let found: Vec<&String> = tests.clone().filter(has_name).collect();
        // A title such as `[1] 1`, by which Gradle has a run of a parameterised test, says no
        // more than the class. A name that could be one of a test and is not known stays unknown.
        let is_a_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
        match self.class.as_deref().map(dotted) {
            Some(class)
                if found.is_empty()
                    && !class.is_empty()
                    && !plain.trim_end().chars().all(is_a_name) =>
            {
                let is_of_it = |key: &&String| {
                    let rest = dotted(key).strip_prefix(&class).map(str::to_string);
                    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
                };
                tests.filter(is_of_it).collect()
            }
            _ => found,
        }
    }
}

/// `tests/test_a.py::A::test_b`, `tests.test_a.A.test_b` and `p.A$B` in one spelling.
fn dotted(name: &str) -> String {
    let (file, rest) = name.split_once("::").unwrap_or((name, ""));
    let file = match file.strip_suffix(".py") {
        Some(module) => module.replace('/', "."),
        None => file.to_string(),
    };
    let all = if rest.is_empty() {
        file
    } else {
        format!("{file}.{rest}")
    };
    all.replace("::", ".").replace('$', ".")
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

    /// The tests that failed according to the reports written since.
    pub fn failed_since(&self, directory: &Path) -> Vec<Failed> {
        let mut failed = Vec::new();
        for (path, written) in &Self::below(directory).0 {
            if self.0.get(path) == Some(written) {
                continue;
            }
            let text = std::fs::read(path).unwrap_or_default();
            let of_file = path.file_stem().unwrap_or_default().to_string_lossy();
            let of_file = of_file.strip_prefix("TEST-").unwrap_or_default();
            for test in failed_in(&String::from_utf8_lossy(&text), of_file) {
                if !failed.contains(&test) {
                    failed.push(test);
                }
            }
        }
        failed
    }
}

/// The tests that a report has as failed. `of_file` is the class for those that name none.
fn failed_in(report: &str, of_file: &str) -> Vec<Failed> {
    // What a test printed stands in here as it is, and a test may print a report.
    let mut text = String::new();
    for (n, part) in report.split("<![CDATA[").enumerate() {
        let after = part.split_once("]]>").map_or("", |(_, after)| after);
        text.push_str(if n == 0 { part } else { after });
    }
    let mut failed = Vec::new();
    for test in text.split("<testcase").skip(1) {
        let test = test.split("</testcase>").next().unwrap_or(test);
        let (attributes, inside) = attributes(test);
        if !["<failure", "<error"].iter().any(|m| inside.contains(m)) {
            continue;
        }
        let of = |name: &str| {
            let found = attributes.iter().find(|(key, _)| *key == name);
            found.map(|(_, value)| value.clone()).unwrap_or_default()
        };
        let class = Some(of("classname")).filter(|class| !class.is_empty());
        let test = Failed {
            class: Some(class.unwrap_or_else(|| of_file.to_string())),
            name: without_the_run(&of("name")).to_string(),
        };
        if !failed.contains(&test) {
            failed.push(test);
        }
    }
    failed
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

/// One run of the command.
pub struct Run {
    output: String,
    status: ExitStatus,
    pub failed: Vec<Failed>,
}

impl Run {
    pub fn of(command: &str, root: &Path) -> Result<Self> {
        let before = Reports::below(root);
        let out = shell(command)
            .current_dir(root)
            // Python goes by the size and the second of the last change to tell whether the
            // bytecode it kept is still that of the source, and `<` is as long as `>`. It ran
            // what a change before had left, also in the project after the last one was undone.
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .output()
            .with_context(|| format!("`{command}` did not start"))?;
        let mut output = String::from_utf8_lossy(&out.stdout).into_owned();
        output.push_str(&String::from_utf8_lossy(&out.stderr));
        let mut failed = failed_in_output(&output);
        failed.extend(before.failed_since(root));
        Ok(Self {
            output,
            status: out.status,
            failed,
        })
    }

    /// Whether nothing was run because the project does not compile. Cargo builds every test
    /// before it runs the first, so where one has run, the compiler error is one that a test
    /// speaks of. What another compiler says is not known here: see `failed_without_a_name`.
    pub fn did_not_compile(&self) -> bool {
        let is_a_result = |line: &str| line.trim_start().starts_with("test result: ");
        (self.output.contains("error[E") || self.output.contains("could not compile"))
            && !self.output.lines().any(is_a_result)
    }

    /// Whether the command failed and nothing says in which test. It may have been one, or a
    /// compiler, or the command itself.
    pub fn failed_without_a_name(&self) -> bool {
        !self.status.success() && self.failed.is_empty()
    }
}

/// Test names a run reported as failing, in cargo's shape:
/// `test some::name ... FAILED`.
fn failed_in_output(output: &str) -> Vec<Failed> {
    let mut failed = Vec::new();
    for line in output.lines() {
        let Some(rest) = line.trim().strip_prefix("test ") else {
            continue;
        };
        // `test result: FAILED. 1 passed; 1 failed` also begins with "test " and
        // also contains FAILED, and counting it invented a failing test called
        // "result:". It matched no indexed symbol so it accused nobody, but it
        // inflated the count this tool reports, which is the number a reader
        // would use to judge how much ground truth a run produced.
        if rest.starts_with("result:") {
            continue;
        }
        let Some((name, status)) = rest.split_once(" ... ") else {
            continue;
        };
        if !status.trim_start().starts_with("FAILED") || name.is_empty() {
            continue;
        }
        let test = Failed {
            class: None,
            name: name
                .rsplit([':', '#', '.'])
                .next()
                .unwrap_or(name)
                .to_string(),
        };
        if !failed.contains(&test) {
            failed.push(test);
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::{Failed, failed_in, failed_in_output};

    /// Cargo's summary line begins with "test " and contains FAILED, exactly as
    /// a failing test does. Counting it invented a failing test called
    /// "result:", which accused nobody, since no symbol answers to that name,
    /// and inflated the number a reader uses to judge how much ground truth a
    /// run produced.
    #[test]
    fn the_summary_line_is_not_a_failing_test() {
        let output = "\
test test_totally_unrelated ... ok
test test_gate_opens ... FAILED
test result: FAILED. 1 passed; 1 failed; 0 ignored
";
        let names: Vec<String> = failed_in_output(output)
            .iter()
            .map(Failed::to_string)
            .collect();
        assert_eq!(names, ["test_gate_opens"]);
    }

    #[test]
    fn a_passing_run_reports_nothing() {
        let output = "test a ... ok\ntest b ... ok\ntest result: ok. 2 passed; 0 failed\n";
        assert!(failed_in_output(output).is_empty());
    }

    #[test]
    fn a_report_is_read_as_xml_and_not_as_text() {
        let report = r#"<testsuite>
            <testcase name='opens' classname='p.OpenTest'/>
            <testcase classname="p.GateTest" name="stays &lt;open&gt; > 1 &amp; &#x27;on&#39;"><failure/></testcase>
            <testcase classname="p.GateTest" name="prints"><system-out><![CDATA[
                <testcase classname="p.Quoted" name="quoted"><failure/></testcase>]]></system-out></testcase>
            <testcase classname="p.GateTest" name="again"><flakyFailure>once</flakyFailure></testcase>
            <testcase name="shuts"><error type="x">y</error></testcase>
            <testcase name="is_skipped" classname="p.GateTest"><skipped/></testcase>
            <testcase name="is_cut_off" classname="p.Ga"#;
        let failed: Vec<String> = failed_in(report, "p.OfFile")
            .iter()
            .map(Failed::to_string)
            .collect();
        assert_eq!(
            failed,
            ["p.GateTest::stays <open> > 1 & 'on'", "p.OfFile::shuts"]
        );
    }

    /// By the runs, one test with 200 of them would count as 200 that the graph had.
    #[test]
    fn the_runs_of_one_test_are_one_test() {
        let case =
            |name: &str| format!("<testcase classname='a' name='{name}'><failure/></testcase>");
        let names = [
            "each(int)[1]",
            "each(int)[2]",
            "test_x[1-a]",
            "test_x[2]",
            "opens [deep]",
        ];
        let failed = failed_in(&names.map(case).concat(), "");
        let failed: Vec<&str> = failed.iter().map(|test| test.name.as_str()).collect();
        assert_eq!(failed, ["each(int)", "test_x", "opens [deep]"]);
    }

    fn among(class: Option<&str>, name: &str, tests: &[&str]) -> Vec<String> {
        let tests: Vec<String> = tests.iter().map(|test| test.to_string()).collect();
        let class = class.map(str::to_string);
        let name = name.to_string();
        Failed { class, name }
            .among(tests.iter())
            .into_iter()
            .cloned()
            .collect()
    }

    /// By the short name alone, a miss in one class is hidden by a hit in the other.
    #[test]
    fn a_class_tells_two_tests_of_one_name_apart() {
        let tests = [
            "p.DoorTest::opens",
            "p.GateTest::opens",
            "q.GateTest::opens",
        ];
        assert_eq!(
            among(Some("p.GateTest"), "opens", &tests),
            ["p.GateTest::opens"]
        );
        assert_eq!(
            among(Some("p.GateTest"), "opens(int)", &tests),
            ["p.GateTest::opens"]
        );
        assert_eq!(among(None, "opens", &tests), tests);
        let tests = ["tests/test_a.py::test_x", "tests/test_b.py::A::test_x"];
        assert_eq!(among(Some("tests.test_b.A"), "test_x", &tests), [tests[1]]);
        assert_eq!(
            among(Some("test_a"), "test_x", &tests),
            [tests[0]],
            "run in tests/"
        );
    }

    /// The index has the method where it is written, and the report where it ran.
    #[test]
    fn an_inherited_test_is_every_one_of_its_name() {
        let tests = ["p.Base::opens", "p.Other::opens", "p.Other::shuts"];
        assert_eq!(among(Some("p.GateTest"), "opens", &tests), tests[..2]);
    }

    /// pytest has a module that it cannot import as a test without a class.
    #[test]
    fn a_module_that_does_not_load_is_all_of_its_tests() {
        let tests = [
            "tests/test_a.py::test_x",
            "tests/test_a.py::A::test_y",
            "tests/test_ab.py::test_z",
        ];
        assert_eq!(among(Some(""), "tests.test_a", &tests), tests[..2]);
        let tests = ["p.GateTest::opens", "p.GateTestTwo::opens"];
        assert_eq!(among(Some("p.GateTest"), "", &tests), tests[..1]);
    }

    #[test]
    fn a_title_is_found_or_stands_for_its_class() {
        let tests = [
            "p.GateTest::stays open for a:b",
            "p.GateTest::opens (deep) when 1.5",
        ];
        for test in tests {
            let name = test.split_once("::").expect("a class").1;
            assert_eq!(among(Some("p.GateTest"), name, &tests), [test]);
        }
        // Gradle has the runs of a parameterised test by what they display.
        let tests = [
            "p.GateTest::each",
            "p.GateTest::opens",
            "p.GateTestTwo::each",
        ];
        assert_eq!(among(Some("p.GateTest"), "[1] 1", &tests), tests[..2]);
        // That is no way out for a test that has a name and that the index does not have.
        assert!(among(Some("p.GateTest"), "shuts()", &tests).is_empty());
        assert!(among(Some("p.OtherTest"), "[1] 1", &tests).is_empty());
    }
}
