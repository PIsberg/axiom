//! A first answer about a change to Java, in the time that it takes to compile what changed.
//!
//! Measured on async-test-lib (2027-01-02): one line changed in one of 363 classes, and the 64
//! tests that are for it, took Maven 76 s. 60 of them went into compiling all 363 and the 712 test
//! classes, because its compiler plugin knows no more than that something changed. The tests
//! themselves took two.
//!
//! So the project's own build runs once and is watched: which classes it made of which source, and
//! how it started the JVM of its tests (`watched.rs`). After that only what changed is compiled,
//! with whoever uses a declaration that changed, and the tests run as the build ran them
//! (`at_once.rs`). Nothing of that is written where the build would find it.
//!
//! **What this says is a first signal and never a verdict.** The build does more than that: it
//! runs checks, generates, packs. Three rules keep the signal worth having:
//!
//! - **The build is asked where this cannot know.** Every `Err` of [`Project::at_once`] is a
//!   reason to run the build, in words. A case that comes up later is one more of them.
//! - **A file is compiled here only after its last version was, with the same classes as the
//!   build's, byte for byte.** That leaves out Lombok, weavers and options that are not known, and
//!   whatever else there is that nobody thought of.
//! - **A test that did not run is named.** It is no part of a green answer.

mod at_once;
mod class_file;
mod kept;
pub mod reports;
mod runner;
mod target;
mod tools;
mod tree;
mod uses;
mod watched;

use crate::reports::{Became, Case};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A build of Maven in a repository.
pub struct Project<'a> {
    pub root: &'a Path,
    /// The files that are the project's, by their paths from the root.
    pub files: &'a BTreeSet<String>,
    /// The directory that Maven is started in.
    pub build: &'a str,
    /// The command that somebody gave for it. None where it is ours, which changes with the tests.
    pub given: Option<&'a str>,
    /// How long one command can take.
    pub timeout: Duration,
}

/// A test class to run.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Wanted {
    pub file: String,
    /// With its package.
    pub class: String,
    /// The names of some of its tests, with `+` between them and `*` in them.
    pub methods: Option<String>,
}

/// Who ran the tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Build,
    Quick,
}

#[derive(Debug)]
pub struct Answer {
    pub by: By,
    /// The source that was compiled here.
    pub compiled: BTreeSet<String>,
    /// By the directory of classes, what the compiler has against the source of it.
    pub did_not_compile: BTreeMap<String, String>,
    /// How many tests of each class passed, failed and were skipped.
    pub ran: BTreeMap<String, [usize; 3]>,
    pub failed: Vec<Case>,
    /// What the compiler of the build refuses beside errors, which nobody looked at here.
    pub not_checked: BTreeSet<String>,
    /// Classes that were wanted here and need what the build makes.
    pub left_out: BTreeMap<String, String>,
    /// What the command said, where it was one.
    pub output: String,
    pub succeeded: bool,
    /// Why the next answer has to come from the build again.
    pub not_kept: Option<String>,
    /// Why there are no results for some of it.
    pub unfinished: Option<String>,
    pub seconds: f64,
    /// How long the build took that was kept.
    pub build_seconds: Option<f64>,
}

/// What would be done without the build.
#[derive(Debug, Default)]
pub struct Plan {
    /// Source to compile. Whoever uses a declaration that is another one then comes on top.
    pub compile: BTreeSet<String>,
    pub gone: BTreeSet<String>,
    /// Other files to copy, by where they go.
    pub copy: BTreeSet<String>,
    /// By the module that they are in.
    pub tests: BTreeMap<String, Vec<String>>,
    pub left_out: BTreeMap<String, String>,
}

impl Answer {
    pub(crate) fn of(by: By) -> Self {
        Self {
            by,
            compiled: BTreeSet::new(),
            did_not_compile: BTreeMap::new(),
            ran: BTreeMap::new(),
            failed: Vec::new(),
            not_checked: BTreeSet::new(),
            left_out: BTreeMap::new(),
            output: String::new(),
            succeeded: true,
            not_kept: None,
            unfinished: None,
            seconds: 0.0,
            build_seconds: None,
        }
    }

    pub(crate) fn add(&mut self, cases: Vec<Case>) {
        for case in cases {
            let class = case.class.split('$').next().unwrap_or_default();
            let counts = self.ran.entry(class.to_string()).or_default();
            counts[case.became as usize] += 1;
            if case.became == Became::Failed {
                self.failed.push(case);
            }
        }
    }

    /// Those of the wanted of which no test was seen.
    pub fn not_seen<'a>(&self, wanted: &'a [Wanted]) -> Vec<&'a str> {
        let is_seen = |class: &str| {
            self.ran
                .get(class)
                .is_some_and(|n| n.iter().sum::<usize>() > 0)
        };
        let wanted = wanted.iter().map(|one| one.class.as_str());
        wanted.filter(|class| !is_seen(class)).collect()
    }
}

impl Project<'_> {
    /// Runs the tests without the build. An error is why only the build can.
    pub fn at_once(&self, wanted: &[Wanted]) -> Result<Answer, String> {
        at_once::run(self, wanted)
    }

    /// What `at_once` would do. An error is why only the build can.
    pub fn plan(&self, wanted: &[Wanted]) -> Result<Plan, String> {
        at_once::plan(self, wanted)
    }

    /// Runs a command of the project that is for these tests, and keeps what it built for the
    /// next time.
    pub fn build(&self, command: &str, wanted: &[Wanted]) -> Result<Answer, String> {
        watched::build(self, command, wanted)
    }

    /// Where it keeps that.
    pub fn directory(root: &Path) -> PathBuf {
        kept::Store::above(root)
    }
}
