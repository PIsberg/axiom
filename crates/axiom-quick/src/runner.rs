//! Runs test classes as the build ran them: with its JVM, its arguments and what it tells JUnit.

use crate::kept::{Entry, Module, Store};
use crate::reports::{Became, Case};
use crate::watched::unescaped;
use crate::{Project, Wanted, tools};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) struct Runner<'a> {
    pub project: &'a Project<'a>,
    pub store: &'a Store,
    pub module: &'a Module,
    pub jar: &'a Path,
    /// Otherwise JUnit has to say which tests are not for this run.
    pub is_whole: bool,
}

/// What came of the tests of one JVM.
pub(crate) struct Ran {
    pub cases: Vec<Case>,
    pub output: String,
    pub unfinished: Option<String>,
    /// The tests of the classes by the name that JUnit has for them, whatever their tags are, and
    /// those for this run. Empty where nobody asked.
    pub tests: BTreeSet<String>,
    pub theirs: BTreeSet<String>,
}

/// What a JVM wrote down, a line for each test and the parts of it.
struct Heard {
    lines: Vec<Vec<String>>,
    output: String,
    timed_out: bool,
}

/// How `Launch.java` is given it, each on a line of its own.
fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

impl Runner<'_> {
    /// The classes that have something to run, when this run is for some tags only.
    pub fn with_tests(&self, wanted: &[Wanted], here: &Path) -> Result<Vec<Wanted>, String> {
        let heard = self.start(wanted, here, "find")?;
        if !heard.lines.iter().any(|line| line[0] == "end") {
            return Err("JUnit did not say which classes have tests".to_string());
        }
        let has = |one: &&Wanted| {
            let is_it = |line: &Vec<String>| line[0] == "has" && line.get(1) == Some(&one.class);
            heard.lines.iter().any(is_it)
        };
        Ok(wanted.iter().filter(has).cloned().collect())
    }

    pub fn run(&self, wanted: &[Wanted], here: &Path) -> Result<Ran, String> {
        let heard = self.start(wanted, here, "run")?;
        let seconds = self.project.timeout.as_secs();
        let unfinished = || format!("the tests did not end in {seconds} s");
        let unfinished = heard.timed_out.then(unfinished);
        let mut cases = Vec::new();
        for line in &heard.lines {
            let became = match line[0].as_str() {
                "passed" => Became::Passed,
                "failed" => Became::Failed,
                "skipped" => Became::Skipped,
                _ => continue,
            };
            let part = |n: usize| line.get(n).cloned().unwrap_or_default();
            cases.push(Case {
                class: part(1),
                name: part(2),
                became,
                why: part(3),
            });
        }
        let is_whole = heard.lines.iter().any(|line| line[0] == "end");
        if !is_whole && unfinished.is_none() {
            return Err("the JVM of the tests ended before they did".to_string());
        }
        let named = |what: &str| {
            let lines = heard.lines.iter().filter(|line| line[0] == what);
            lines.filter_map(|line| line.get(1).cloned()).collect()
        };
        Ok(Ran {
            cases,
            tests: named("test"),
            theirs: named("for-this"),
            output: heard.output,
            unfinished,
        })
    }

    fn start(&self, wanted: &[Wanted], here: &Path, how: &str) -> Result<Heard, String> {
        let failed = |e: std::io::Error| format!("the tests cannot be started: {e}");
        let of_entry = |entry: &Entry| match entry {
            Entry::Output(one) => self.store.classes(one),
            Entry::Jar(jar, _) => PathBuf::from(jar),
        };
        let Module {
            jvm, path, behind, ..
        } = self.module;
        let path = path.iter().chain(behind).map(of_entry);
        let path = std::env::join_paths(path.chain([self.jar.to_path_buf()]));
        let path = path.map_err(|e| e.to_string())?;
        std::fs::create_dir_all(here).map_err(failed)?;
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let (tests, results) = (here.join("tests"), here.join("results"));
        let settings = jvm.settings.iter();
        let settings = settings.map(|(name, value)| format!("@{name}={}\n", escaped(value)));
        let named = wanted.iter().map(|one| match &one.methods {
            Some(methods) => format!("{}#{methods}\n", one.class),
            None => format!("{}\n", one.class),
        });
        let is_asked = !self.is_whole && jvm.runner == "platform";
        let more = is_asked.then(|| "@all-tests=yes\n".to_string());
        let asked: String = settings.chain(more).chain(named).collect();
        std::fs::write(&tests, asked).map_err(failed)?;
        let mut arguments: Vec<String> = jvm.arguments.clone();
        let properties = jvm.properties.iter();
        arguments.extend(properties.map(|(name, value)| format!("-D{name}={value}")));
        arguments.extend(["-cp".to_string(), path.to_string_lossy().into_owned()]);
        arguments.extend(["axiom.quick.Launch", how, &jvm.runner].map(str::to_string));
        arguments.extend([text(&tests), text(&results)]);
        let file = here.join("arguments");
        std::fs::write(&file, tools::arguments(&arguments)).map_err(failed)?;
        let mut command = Command::new(tools::java_of(&jvm.home));
        command
            .arg(format!("@{}", file.display()))
            .current_dir(&jvm.directory);
        let timeout = self.project.timeout;
        let done = axiom_vmm::native::run_with(command, &jvm.environment, timeout);
        let done = done.map_err(failed)?;
        let said = std::fs::read_to_string(&results).unwrap_or_default();
        let parts = |line: &str| line.split('\t').map(unescaped).collect();
        let lines: Vec<Vec<String>> = said.lines().map(parts).collect();
        if let Some(line) = lines.iter().find(|line| line[0] == "broken") {
            let why = line.get(1).and_then(|why| why.lines().next());
            return Err(format!(
                "JUnit could not be started as the build does it: {}",
                why.unwrap_or("")
            ));
        }
        Ok(Heard {
            lines,
            output: format!("{}{}", done.stdout, done.stderr),
            timed_out: done.timed_out,
        })
    }
}
