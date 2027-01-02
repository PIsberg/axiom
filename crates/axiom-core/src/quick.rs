//! `axiom quick`: a first answer from the tests of a Java project, in seconds where its build takes
//! a minute. `axiom-quick` does it; here is which tests, by which build, and what the answer says.
//!
//! It never says that something passed. An agent reads `GREEN_SO_FAR` as a reason to go on, and
//! `confirm_with` has the command that settles it.

use crate::affected::Affected;
use crate::commands::{self, Manifests, can_be_said, jvm, quoted};
use crate::git::{git, is_not_ours};
use crate::mcp::on_one_line;
use axiom_ast::AstIndex;
use axiom_quick::reports::Case;
use axiom_quick::{Answer, By, Plan, Project, Wanted};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How many test classes are run when nobody names them.
const AT_ONCE: usize = 50;
/// How many of a list an answer has.
const NAMED: usize = 20;
/// How many lines of what a compiler or a build says, and of one failure.
const LINES: usize = 40;
const OF_A_FAILURE: usize = 8;

/// What somebody wants to know.
pub struct Asked<'a> {
    /// A directory in the repository.
    pub dir: &'a Path,
    /// Names of test classes as Maven takes them: `GateTest`, `shop.Gate*`, `GateTest#opens`.
    pub tests: Vec<String>,
    /// Where no test is named, the change that they are for.
    pub since: &'a str,
    /// The command that builds and runs them, in place of the one that is made here.
    pub command: Option<&'a str>,
    pub timeout: Duration,
}

/// The tests of one build.
struct Part {
    /// The directory that Maven is started in.
    build: String,
    command: String,
    wanted: Vec<Wanted>,
}

/// What was asked for, looked up.
pub struct Quick {
    root: PathBuf,
    files: BTreeSet<String>,
    timeout: Duration,
    parts: Vec<Part>,
    /// Test classes that are not run here, and why.
    left: BTreeMap<String, String>,
    /// What a change can break beside what runs here.
    beside: Option<String>,
    /// The command that was given, if one was.
    given: Option<String>,
}

/// The quick answer beside that of the build about the same tests.
#[derive(Debug)]
pub struct Compared {
    pub quick_seconds: f64,
    pub build_seconds: f64,
    /// What one says and the other does not.
    pub differences: Vec<String>,
    /// The classes that the build ended before, with a red test in another module.
    pub not_reached: Vec<String>,
}

/// What came out.
pub struct Said {
    pub answer: Value,
    /// False when something failed or nothing is known.
    pub is_green: bool,
    pub compared: Vec<Compared>,
}

/// A file with tests, as far as its text shows it, when many match a name.
fn has_tests(path: &str, text: &str) -> bool {
    let name = class_of(path);
    let declares = |mark: &str| text.contains(&format!("{mark} {name}"));
    let is_abstract =
        declares("abstract class") || declares("@interface") || declares(" interface");
    let is_mark = |part: &str| {
        let end = part
            .find(|c: char| !c.is_alphanumeric())
            .unwrap_or(part.len());
        let name = &part[..end];
        name.ends_with("Test") || matches!(name, "TestFactory" | "TestTemplate" | "Property")
    };
    !is_abstract && (text.split('@').skip(1).any(is_mark) || text.contains("extends "))
}

/// What Maven is told a test by. It goes into a command, so `split` looks at the same.
fn name_for_maven(one: &Wanted) -> &str {
    one.class.rsplit('.').next().unwrap_or(&one.class)
}

fn class_of(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.split('.').next().unwrap_or(name)
}

fn package_of(text: &str) -> &str {
    let line = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("package "));
    line.map_or("", |rest| {
        rest.split([';', '/']).next().unwrap_or("").trim()
    })
}

fn with_package(text: &str, class: &str) -> String {
    match package_of(text) {
        "" => class.to_string(),
        package => format!("{package}.{class}"),
    }
}

/// Whether a name fits one with `*` in it.
fn fits(name: &str, pattern: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = name.strip_prefix(parts.next().unwrap_or("")) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}

/// One of the names that were asked for, which goes into a command.
fn is_pattern(pattern: &str) -> bool {
    let (class, methods) = pattern.split_once('#').unwrap_or((pattern, "x"));
    let is_in = |c: char| commands::is_letter(c) || "_*".contains(c);
    !class.is_empty()
        && class.chars().all(|c| is_in(c) || c == '.')
        && !methods.is_empty()
        && methods.chars().all(|c| is_in(c) || c == '+')
}

impl Quick {
    /// Finds the tests. `known` is an index whose reading of files can be used again.
    pub fn of(asked: &Asked, known: &AstIndex) -> Result<Self, String> {
        let top = git(asked.dir, &["rev-parse", "--show-toplevel"])?;
        let root = PathBuf::from(top.trim_end_matches(['\r', '\n']));
        if let Some(why) = is_not_ours(&root, "quick")? {
            return Err(format!("Nothing was run: {why}."));
        }
        let listed = git(&root, &["ls-files", "-z", "-co", "--exclude-standard"])?;
        let files = listed.split('\0').filter(|path| !path.is_empty());
        let mut quick = Self {
            files: files.map(str::to_string).collect(),
            root,
            timeout: asked.timeout,
            parts: Vec::new(),
            left: BTreeMap::new(),
            beside: None,
            given: asked.command.map(str::to_string),
        };
        let top = quick.root.clone();
        let index = AstIndex::at(&top);
        let manifests = Manifests::of(&index, &top);
        let wanted = match asked.tests.is_empty() {
            true => quick.affected(asked, known, &manifests)?,
            false => quick.named(&asked.tests)?,
        };
        quick.split(asked, wanted, &manifests)?;
        Ok(quick)
    }

    /// The test classes of these names. By the name of a file, since a scan of the tree takes
    /// longer than the tests.
    fn named(&self, patterns: &[String]) -> Result<Vec<Wanted>, String> {
        let mut found: BTreeMap<(String, String), Wanted> = BTreeMap::new();
        for pattern in patterns {
            if !is_pattern(pattern) {
                return Err(format!(
                    "{pattern:?} is no name of a test class. Use GateTest, shop.GateTest, Gate* or GateTest#opens."
                ));
            }
            let (class, methods) = match pattern.split_once('#') {
                Some((class, methods)) => (class, Some(methods.to_string())),
                None => (pattern.as_str(), None),
            };
            let (package, simple) = match class.rsplit_once('.') {
                Some((package, simple)) => (Some(package), simple),
                None => (None, class),
            };
            let mut all = Vec::new();
            for path in &self.files {
                let is_jvm = [".java", ".kt", ".scala"]
                    .iter()
                    .any(|end| path.ends_with(end));
                if !is_jvm || path.contains("/main/") || !fits(class_of(path), simple) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(self.root.join(path)) else {
                    continue;
                };
                if package.is_some_and(|package| !fits(package_of(&text), package)) {
                    continue;
                }
                if !simple.contains('*') || has_tests(path, &text) {
                    all.push(Wanted {
                        file: path.clone(),
                        class: with_package(&text, class_of(path)),
                        methods: methods.clone(),
                    });
                }
            }
            if all.is_empty() {
                return Err(format!("No file has a test class that {pattern} names."));
            }
            for one in all {
                let key = (one.file.clone(), one.class.clone());
                let known = found.entry(key).or_insert_with(|| one.clone());
                // All of a class is more than some of it.
                known.methods = match (known.methods.take(), one.methods) {
                    (Some(a), Some(b)) if a != b => Some(format!("{a}+{b}")),
                    (Some(a), Some(_)) => Some(a),
                    _ => None,
                };
            }
        }
        Ok(found.into_values().collect())
    }

    /// The test classes that the change can break, the nearest ones where they are many.
    fn affected(
        &mut self,
        asked: &Asked,
        known: &AstIndex,
        manifests: &Manifests,
    ) -> Result<Vec<Wanted>, String> {
        let (found, now) = Affected::with_graph(asked.dir, asked.since, known)?;
        if found.files.is_empty() {
            return Err(format!("Nothing changed since {}.", asked.since));
        }
        // What is in another build uses what was installed of this one, and not what is here.
        let own = found
            .files
            .iter()
            .filter_map(|file| manifests.build_of(file));
        let own: BTreeSet<(&str, &str)> = own.collect();
        let classes = |tests: &BTreeSet<String>| {
            let mut all: BTreeSet<(String, String)> = BTreeSet::new();
            for (file, keys) in now.by_file(tests) {
                if manifests
                    .build_of(&file)
                    .is_some_and(|build| own.contains(&build))
                {
                    let keys = keys.into_iter();
                    all.extend(keys.map(|key| (file.clone(), now.outer_class(key).to_string())));
                }
            }
            all
        };
        let all = classes(&found.tests);
        let mut near = all.clone();
        if all.len() > AT_ONCE {
            let mut tests: BTreeSet<String> = BTreeSet::new();
            for symbol in &found.symbols {
                tests.extend(found.tests.get(symbol).cloned());
                let reached = now.compute_blast_radius(symbol, 1);
                let reached = reached.into_iter().flat_map(|radius| radius.impacted_tests);
                tests.extend(reached.filter(|test| found.tests.contains(test)));
            }
            near = classes(&tests);
            while near.len() > AT_ONCE {
                near.pop_last();
            }
        }
        let more = all.len() - near.len();
        self.beside = if let Some(why) = found.reasons.first() {
            Some(format!(
                "every test has to run before this is finished: {why}"
            ))
        } else if more > 0 {
            Some(format!(
                "{more} more test classes can fail by this change, and axiom affected has the commands for them"
            ))
        } else {
            None
        };
        if near.is_empty() {
            return Err(format!(
                "No test of Java in the build of what changed since {} is known to reach it. Name the tests to run.",
                asked.since
            ));
        }
        let wanted = near.into_iter().map(|(file, class)| {
            let text = std::fs::read_to_string(self.root.join(&file)).unwrap_or_default();
            Wanted {
                class: with_package(&text, &class),
                file,
                methods: None,
            }
        });
        Ok(wanted.collect())
    }

    /// Gives each test to its build.
    fn split(
        &mut self,
        asked: &Asked,
        wanted: Vec<Wanted>,
        manifests: &Manifests,
    ) -> Result<(), String> {
        let mut builds: BTreeMap<String, Vec<Wanted>> = BTreeMap::new();
        for one in wanted {
            let class = class_of(&one.file);
            let why = match manifests.build_of(&one.file) {
                Some(("mvn", _)) if jvm::is_for_failsafe(class) => {
                    "Maven runs a class of that name with Failsafe, in `mvn verify`"
                }
                // The command is run here, and a repository names its classes and its files. The
                // two can be different in Kotlin.
                Some(("mvn", _)) if !commands::is_name(name_for_maven(&one)) => {
                    "its name cannot stand in a command"
                }
                Some(("mvn", dir)) if can_be_said(dir) => {
                    builds.entry(dir.to_string()).or_default().push(one);
                    continue;
                }
                Some(("gradle", _)) => {
                    "only Maven is known here so far, and this is built by Gradle"
                }
                _ => "no build of Maven is known that runs it",
            };
            self.left.insert(one.class, why.to_string());
        }
        if builds.is_empty() {
            let (class, why) = self
                .left
                .first_key_value()
                .ok_or("There is no test to run.")?;
            return Err(format!("Nothing was run: of {class}, {why}."));
        }
        if asked.command.is_some() && builds.len() > 1 {
            return Err("One command was given, and the tests are in several builds.".to_string());
        }
        for (build, wanted) in builds {
            let command = match asked.command {
                Some(command) => command.to_string(),
                None => maven(&build, &wanted, &asked.tests, manifests)?,
            };
            self.parts.push(Part {
                build,
                command,
                wanted,
            });
        }
        Ok(())
    }

    fn project<'a>(&'a self, part: &'a Part) -> Project<'a> {
        Project {
            root: &self.root,
            files: &self.files,
            build: &part.build,
            given: self.given.as_deref(),
            timeout: self.timeout,
        }
    }

    /// Runs the tests, and the build where that is not enough. With `is_checked` it runs the build
    /// in any case, and compares.
    pub fn run(&self, is_checked: bool) -> Result<Said, String> {
        let mut runs = Vec::new();
        let mut compared = Vec::new();
        for part in &self.parts {
            let project = self.project(part);
            let (answer, why) = match project.at_once(&part.wanted) {
                Ok(answer) => (answer, None),
                Err(why) => (project.build(&part.command, &part.wanted)?, Some(why)),
            };
            if is_checked && why.is_none() {
                let build = project.build(&part.command, &part.wanted)?;
                compared.push(compare(part, &answer, &build));
            }
            runs.push((part, answer, why));
        }
        Ok(self.say(&runs, compared))
    }

    fn say(&self, runs: &[(&Part, Answer, Option<String>)], compared: Vec<Compared>) -> Said {
        let mut not_run = self.left.clone();
        let mut counts = [0, 0, 0];
        let mut failures: Vec<&Case> = Vec::new();
        let mut wrong: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        let mut parts = Vec::new();
        for (part, answer, why) in runs {
            for class in answer.ran.values() {
                (0..3).for_each(|n| counts[n] += class[n]);
            }
            failures.extend(&answer.failed);
            let output = || {
                answer
                    .output
                    .lines()
                    .filter(|line| line.starts_with("[ERROR]"))
            };
            for (place, said) in &answer.did_not_compile {
                wrong.insert(place.clone(), said.lines().take(LINES).collect());
            }
            let mut because = answer.unfinished.clone();
            if answer.by == By::Build && !answer.succeeded && answer.failed.is_empty() {
                if output().any(|line| line.contains("COMPILATION ERROR")) {
                    wrong.insert(part.build.clone(), output().take(LINES).collect());
                } else {
                    let last = answer
                        .output
                        .lines()
                        .rev()
                        .find(|line| !line.trim().is_empty());
                    let said = output().next().or(last).unwrap_or("it says nothing");
                    because = Some(format!("the build failed: {said}"));
                }
            }
            for class in answer.not_seen(&part.wanted) {
                let why = answer.left_out.get(class).or(because.as_ref()).cloned();
                let why = why.unwrap_or_else(|| match wrong.is_empty() {
                    true => "no test of it was seen".to_string(),
                    false => "it does not compile".to_string(),
                });
                not_run.insert(class.to_string(), why);
            }
            let mut run = json!({
                "ran_by": match answer.by {
                    By::Quick => "axiom",
                    By::Build => "build",
                },
                "seconds": tenths(answer.seconds),
                "confirm_with": part.command,
            });
            let fields = [
                ("build", (!part.build.is_empty()).then(|| json!(part.build))),
                ("why_the_build", why.as_ref().map(|why| json!(why))),
                (
                    "the_build_took",
                    answer.build_seconds.map(|s| json!(tenths(s))),
                ),
                ("compiled", shown(answer.compiled.iter())),
                ("not_checked", shown(answer.not_checked.iter())),
                (
                    "next_time_the_build_again",
                    answer.not_kept.as_ref().map(|why| json!(why)),
                ),
            ];
            for (name, value) in fields {
                if let Some(value) = value {
                    run[name] = value;
                }
            }
            parts.push(run);
        }
        let is_red = !failures.is_empty() || !wrong.is_empty();
        let is_green = !is_red && not_run.is_empty() && counts[0] > 0;
        let signal = match (is_red, is_green) {
            (true, _) => "RED",
            (_, true) => "GREEN_SO_FAR",
            _ => "NOT_ESTABLISHED",
        };
        let mut answer = json!({
            "signal": signal,
            "tests_passed": counts[0],
            "tests_failed": counts[1],
            "tests_skipped": counts[2],
            "runs": parts,
            "note": "A first signal, and no verdict: tests ran, no other check of the build did, and nothing was recorded. Run confirm_with by axiom_run_tests before you rely on it.",
        });
        let shown_failures = failures.iter().take(NAMED);
        let failure = |case: &&Case| {
            let why: Vec<&str> = case.why.lines().take(OF_A_FAILURE).collect();
            json!({ "test": format!("{}::{}", case.class, case.name), "why": why.join("\n") })
        };
        let fields = [
            (
                "failures",
                (!failures.is_empty()).then(|| shown_failures.map(failure).collect()),
            ),
            (
                "does_not_compile",
                (!wrong.is_empty()).then(|| json!(wrong)),
            ),
            ("not_run", (!not_run.is_empty()).then(|| json!(not_run))),
            ("beside_these", self.beside.as_ref().map(|more| json!(more))),
        ];
        for (name, value) in fields {
            if let Some(value) = value {
                answer[name] = value;
            }
        }
        if !compared.is_empty() {
            let one = |one: &Compared| {
                let mut said = json!({
                    "quick_seconds": tenths(one.quick_seconds),
                    "build_seconds": tenths(one.build_seconds),
                    "differences": one.differences,
                });
                if !one.not_reached.is_empty() {
                    said["the_build_ended_before"] = json!(one.not_reached);
                }
                said
            };
            answer["compared_with_the_build"] = compared.iter().map(one).collect();
        }
        Said {
            answer,
            is_green,
            compared,
        }
    }

    /// What would be compiled and run, and what needs the build.
    pub fn plan(&self) -> Value {
        let builds = self.parts.iter().map(|part| {
            let tests = part.wanted.iter().map(|one| one.class.clone());
            let all: BTreeSet<String> = tests.collect();
            match self.project(part).plan(&part.wanted) {
                Ok(Plan {
                    compile,
                    gone,
                    copy,
                    tests,
                    left_out,
                }) => json!({
                    "build": part.build,
                    "full_build_required": false,
                    "units_to_compile": compile,
                    "and_then": "whoever uses a declaration that turns out to be another one",
                    "units_gone": gone,
                    "files_to_copy": copy,
                    "units_to_test": tests,
                    "left_out": left_out,
                }),
                Err(why) => json!({
                    "build": part.build,
                    "full_build_required": true,
                    "reason": why,
                    "units_to_test": all,
                    "command": part.command,
                }),
            }
        });
        json!({ "plan": builds.collect::<Vec<Value>>(), "not_run": self.left })
    }
}

fn tenths(seconds: f64) -> f64 {
    (seconds * 10.0).round() / 10.0
}

fn shown<'a>(all: impl ExactSizeIterator<Item = &'a String>) -> Option<Value> {
    let more = all.len().saturating_sub(NAMED);
    let mut first: Vec<String> = all.take(NAMED).cloned().collect();
    if first.is_empty() {
        return None;
    }
    first.extend((more > 0).then(|| format!("and {more} more")));
    Some(json!(first))
}

/// What the two say about the classes that were asked for. By class and by how many, since a
/// runner can call a test of a table something else.
fn compare(part: &Part, quick: &Answer, build: &Answer) -> Compared {
    let (mut differences, mut not_reached) = (Vec::new(), Vec::new());
    let how = |answer: &Answer| {
        let said = answer
            .output
            .lines()
            .skip_while(|line| !line.contains("COMPILATION ERROR"));
        let is_error = |line: &&str| line.starts_with("[ERROR]") && line.contains(".java");
        match (answer.did_not_compile.is_empty(), answer.succeeded) {
            (false, _) => "does not compile".to_string(),
            (_, true) => "is green".to_string(),
            _ => match said.skip(1).find(is_error) {
                Some(line) => format!("does not compile: {}", on_one_line(line)),
                None => "is red".to_string(),
            },
        }
    };
    let is_same = quick.succeeded == build.succeeded;
    if !is_same && quick.left_out.is_empty() {
        differences.push(format!(
            "quick {}, and the build {}",
            how(quick),
            how(build)
        ));
    }
    if quick.did_not_compile.is_empty() {
        for one in &part.wanted {
            if quick.left_out.contains_key(&one.class) {
                continue;
            }
            let [a, b] = [quick, build]
                .map(|answer| answer.ran.get(&one.class).copied().unwrap_or_default());
            // It ends with the first module that has a red test, or the first run of its tests.
            let is_part = (0..3).all(|n| b[n] <= a[n]);
            if is_part && a != b && !build.failed.is_empty() && !quick.failed.is_empty() {
                not_reached.push(one.class.clone());
            } else if a != b {
                let class = &one.class;
                differences.push(format!(
                    "{class}: {} passed, {} failed and {} skipped, and in the build {}, {} and {}",
                    a[0], a[1], a[2], b[0], b[1], b[2]
                ));
            }
        }
    }
    Compared {
        quick_seconds: quick.seconds,
        build_seconds: build.seconds,
        differences,
        not_reached,
    }
}

/// The command for these tests. The names are used as they were given, so that it runs the same.
fn maven(
    build: &str,
    wanted: &[Wanted],
    named: &[String],
    manifests: &Manifests,
) -> Result<String, String> {
    let start = match build {
        "" => "mvn test".to_string(),
        dir => format!("mvn -f {} test", quoted(dir)),
    };
    let modules: Option<BTreeSet<&str>> = wanted
        .iter()
        .map(|one| manifests.above(&one.file, &["pom.xml"]).next())
        .collect();
    let modules = modules.ok_or("A test is in no module of Maven.")?;
    let below = modules.iter().map(|dir| commands::below(build, dir));
    let below: Vec<&str> = below.collect();
    if let Some(dir) = below
        .iter()
        .find(|dir| !can_be_said(dir) || dir.contains(','))
    {
        return Err(format!(
            "{dir:?} cannot stand in a command. Give one with test_command."
        ));
    }
    // What is in the directory of the build is built with all of it.
    let only = match below.contains(&"") {
        true => String::new(),
        false => format!(" -pl {} -am", quoted(&below.join(","))),
    };
    let classes = wanted.iter().map(|one| name_for_maven(one).to_string());
    let tests: BTreeSet<String> = match named.is_empty() {
        true => classes.collect(),
        false => named.iter().cloned().collect(),
    };
    let tests: Vec<String> = tests.into_iter().collect();
    // Both in quotes, for what PowerShell makes of a dot and a comma.
    Ok(format!(
        "{start}{only} \"-Dsurefire.failIfNoSpecifiedTests=false\" \"-Dtest={}\"",
        tests.join(",")
    ))
}

#[cfg(test)]
mod tests {
    use super::{fits, is_pattern};

    #[test]
    fn a_name_fits_a_pattern() {
        for (name, pattern) in [
            ("PriceTest", "PriceTest"),
            ("PriceTest", "*Test"),
            ("PriceTest", "P*Te*"),
            ("PriceTest", "*"),
            ("aa", "a*a"),
        ] {
            assert!(fits(name, pattern), "{name} {pattern}");
        }
        for (name, pattern) in [
            ("PriceTest", "Price"),
            ("PriceTest", "*Tests"),
            ("PriceTest", "Test*"),
            ("a", "a*a"),
        ] {
            assert!(!fits(name, pattern), "{name} {pattern}");
        }
    }

    #[test]
    fn a_pattern_cannot_say_more_to_the_shell() {
        for pattern in [
            "PriceTest",
            "shop.*Test",
            "PriceTest#adds+many",
            "Price$InnerTest",
        ] {
            assert_eq!(is_pattern(pattern), !pattern.contains('$'), "{pattern}");
        }
        for pattern in [
            "",
            "#adds",
            "PriceTest#",
            "a b",
            "a;b",
            "$(x)",
            "`x`",
            "a\"b",
            "a%b%",
            "a&b",
        ] {
            assert!(!is_pattern(pattern), "{pattern}");
        }
    }
}
