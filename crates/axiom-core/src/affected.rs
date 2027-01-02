//! Which tests a change can make fail, for a run that leaves out the others.
//!
//! `axiom_get_blast_radius` says what to run first after one symbol changed. To leave tests
//! out takes more: every line that changed has to be accounted for, with its symbols followed
//! as far as they go, and what cannot be followed has to be said. A changed manifest, a file
//! in a language that is not read or a test's data that nothing names are each a reason to run
//! everything.

use crate::commands;
use crate::git::{blobs, git};
use crate::recording::{Body, Recording};
use crate::services::Services;
use axiom_ast::{AstIndex, FileChange};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The change between a commit and the files as they are, and what it can reach.
#[derive(Debug, Default)]
pub struct Affected {
    /// The commit that it was compared with.
    pub since: String,
    pub root: PathBuf,
    pub files: Vec<String>,
    /// The symbols that are new, have another text or use something else than before, and
    /// those that are gone.
    pub symbols: BTreeSet<String>,
    /// Why the tests below are not enough. None when they are.
    pub reasons: Vec<String>,
    pub tests: BTreeSet<String>,
    pub total: usize,
    /// Symbols that changed and that no test leads to.
    pub untested: Vec<String>,
    /// Files that changed and that are taken for something no test reads.
    pub unread: Vec<String>,
    pub commands: Vec<String>,
    /// Tests for which there is no telling how they are run.
    pub by_hand: Vec<String>,
    /// Why some of those have no command, though something runs the tests beside them.
    pub why_by_hand: BTreeSet<&'static str>,
    /// What a recorded run said to this, if there is one.
    pub recorded: Option<Recorded>,
    /// The tests that a recording has with what changed, whatever the graph says.
    seen: BTreeSet<String>,
    /// Those of the untested that something out of sight can run.
    unled: Vec<String>,
    /// What changed only in its body, which was asked of a recording.
    asked: BTreeSet<String>,
    services: Arc<Services>,
}

/// What became of a recording.
#[derive(Debug)]
pub enum Recorded {
    Used {
        /// The commit that it is of.
        at: String,
        /// Tests that lead to what changed and did not run it.
        left_out: usize,
        /// Tests that ran or read it, and that the graph does not lead to.
        added: usize,
    },
    NotUsed(String),
}

/// One file that git says is another one.
struct Changed {
    path: String,
    /// Its blob in the commit, when it was there.
    was: Option<String>,
    is_there: bool,
    is_file: bool,
}

/// How many of a long list an answer names.
const NAMED: usize = 100;
/// How many commands an answer has. A repository can have a build in each of its examples.
const COMMANDS: usize = 40;

impl Affected {
    /// The tests that the change since `rev` can make fail, committed or not. What was
    /// committed there after this branch left it is no part of the change.
    pub fn since(dir: &Path, rev: &str) -> Result<Self, String> {
        Self::since_beside(dir, rev, &AstIndex::new())
    }

    /// The same for who asks more than once. The tree is read anew, and nothing but what is worked
    /// out of the text of a file is kept in `known` for the next answer.
    pub fn since_beside(dir: &Path, rev: &str, known: &AstIndex) -> Result<Self, String> {
        Self::with_graph(dir, rev, known).map(|(found, _)| found)
    }

    /// The same, with the graph of the code as it is now.
    pub(crate) fn with_graph(
        dir: &Path,
        rev: &str,
        known: &AstIndex,
    ) -> Result<(Self, AstIndex), String> {
        let commit = format!("{rev}^{{commit}}");
        let commit = git(dir, &["rev-parse", "--verify", "--end-of-options", &commit])
            .map_err(|why| format!("There is no commit {rev} to compare with: {why}"))?;
        let top = git(dir, &["rev-parse", "--show-toplevel"])?;
        let root = PathBuf::from(top.trim_end_matches(['\r', '\n']));
        let base = git(&root, &["merge-base", commit.trim(), "HEAD"]).map_err(|why| {
            format!("{rev} and HEAD have no common commit here, which a shallow clone can be the reason of: {why}")
        })?;
        let base = base.trim().to_string();

        let mut found = Self {
            since: base.clone(),
            root: root.clone(),
            services: Arc::new(Services::of(&root)?),
            ..Self::default()
        };
        let changed = changed_files(&root, &base)?;
        found.files = changed.iter().map(|file| file.path.clone()).collect();
        let now = known.beside();
        let summary = now.scan_directory(&root).map_err(|e| e.to_string())?;
        found.services.provide(&root, &now);
        found.total = now.total_tests_count();
        if changed.is_empty() {
            return Ok((found, now));
        }
        for file in &summary.unread {
            found.reasons.push(format!("{file} cannot be read"));
        }
        let unread = found.reasons.clone();
        found.follow(&changed, &now, None)?;

        let every = now.test_symbol_paths().into_iter().collect();
        if let Some(why) = Recording::is_not_ours(&root)? {
            found.recorded = Some(Recorded::NotUsed(why));
        } else if let Some(ran) = Recording::load(&root)? {
            found.recorded = Some(match found.since_recorded(&ran, &now) {
                Ok(possible) if possible.reasons.is_empty() && unread.is_empty() => {
                    let used = found.go_by(&ran, &possible, &every);
                    // Whether a test that was recorded runs these is known.
                    found.unled.retain(|key| !possible.asked.contains(key));
                    used
                }
                Ok(possible) => {
                    let why = possible.reasons.iter().chain(&unread).next();
                    let why = why.map_or("", String::as_str);
                    Recorded::NotUsed(format!("since {}, {why}", ran.at))
                }
                Err(why) => Recorded::NotUsed(why),
            });
        }
        if let Some(first) = found.unled.first() {
            let more = match found.unled.len() - 1 {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            found.reasons.push(format!(
                "nothing leads from {first}{more} to a test, so there is none or something runs it that the code does not show"
            ));
        }
        let to_run = if found.reasons.is_empty() {
            &found.tests
        } else {
            &every
        };
        let to_run = commands::to_run(&now, &root, &found.files, to_run, &every);
        (found.commands, found.by_hand) = (to_run.commands, to_run.by_hand);
        found.why_by_hand = to_run.because;
        Ok((found, now))
    }

    /// What can fail that did not when a run was recorded. It passed then, so what cannot
    /// have changed for a test since is as good as another run of it.
    fn since_recorded(&self, ran: &Recording, now: &AstIndex) -> Result<Self, String> {
        let commit = format!("{}^{{commit}}", ran.at);
        git(&self.root, &["cat-file", "-e", &commit])
            .map_err(|_| format!("the commit {} that was recorded is not here", ran.at))?;
        let mut possible = Self {
            root: self.root.clone(),
            services: self.services.clone(),
            ..Self::default()
        };
        let changed = changed_files(&self.root, &ran.at)?;
        possible.follow(&changed, now, Some((ran, self)))?;
        Ok(possible)
    }

    /// Keeps the tests that are in both answers, since each of the two is enough to leave
    /// one out, and those that were seen with what changed.
    fn go_by(&mut self, ran: &Recording, possible: &Self, every: &BTreeSet<String>) -> Recorded {
        let known = if self.reasons.is_empty() && self.unled.is_empty() {
            &self.tests
        } else {
            every
        };
        let mut kept: BTreeSet<String> = known.intersection(&possible.tests).cloned().collect();
        kept.extend(possible.seen.intersection(every).cloned());
        let used = Recorded::Used {
            at: ran.at.clone(),
            left_out: known.difference(&kept).count(),
            added: kept.difference(known).count(),
        };
        self.reasons.clear();
        self.unread.retain(|file| !ran.was_read(file));
        self.tests = kept;
        used
    }

    /// Follows each change to the tests. With a recording, what has only another body is
    /// asked of that, and nothing is kept but the tests and the reasons. The other answer is
    /// the one that it is for, which can be about a part of what changed since.
    fn follow(
        &mut self,
        changed: &[Changed],
        now: &AstIndex,
        ran: Option<(&Recording, &Self)>,
    ) -> Result<(), String> {
        let came_or_went = changed
            .iter()
            .filter(|file| file.was.is_none() || !file.is_there);
        let others: Vec<&str> = came_or_went.map(|file| file.path.as_str()).collect();
        let ids: Vec<&str> = changed
            .iter()
            .filter_map(|file| file.was.as_deref())
            .collect();
        let mut blobs = blobs(&self.root, &ids)?.into_iter();
        let text = |bytes: Option<Vec<u8>>| match bytes {
            Some(bytes) => axiom_ast::decoded(bytes).map(Some).ok_or(()),
            None => Ok(None),
        };
        let was = changed.iter().map(|file| {
            // A text that is none is in no graph, before or after.
            let bytes = file.was.as_ref().and_then(|_| blobs.next());
            text(bytes).unwrap_or(None)
        });
        let was: Vec<Option<String>> = was.collect();
        let of_file = |(file, was): (&Changed, &Option<String>)| {
            let path = file.path.as_str();
            // Scripts of a service are no source of the project.
            if !file.is_file || is_documentation(path) || was.is_some() != file.was.is_some() {
                return Ok(None);
            }
            let is = file.is_there.then(|| std::fs::read(self.root.join(path)));
            let is = is
                .transpose()
                .map_err(|e| format!("{path} cannot be read: {e}"))?;
            let Ok(is) = text(is) else { return Ok(None) };
            Ok(AstIndex::file_change(
                path,
                was.as_deref(),
                is.as_deref(),
                &others,
            ))
        };
        let changes: Result<Vec<Option<FileChange>>, String> =
            changed.par_iter().zip(&was).map(of_file).collect();

        let mut seeds: BTreeSet<String> = BTreeSet::new();
        let mut gone: BTreeSet<String> = BTreeSet::new();
        // What an import names, with the file and the line it is in.
        let mut names: Vec<(BTreeSet<String>, &str, String)> = Vec::new();
        let mut needs_old = false;
        let mut bodies: Vec<Body> = Vec::new();
        let mut only_bodies: BTreeSet<String> = BTreeSet::new();
        // The files in which nothing but bodies is different. The recording has who opened those.
        let mut recorded: BTreeSet<&str> = BTreeSet::new();
        let mut before: HashMap<String, Option<String>> = HashMap::new();
        for ((file, was), change) in changed.iter().zip(was).zip(changes?) {
            let path = file.path.as_str();
            if !file.is_file {
                self.reasons
                    .push(format!("{path} is a link or a submodule"));
                continue;
            }
            if is_build_code(path) {
                self.reasons.push(format!("{path} is a part of the build"));
                continue;
            }
            // Whoever asks for a service names it, and only they can tell what it gained or lost.
            let service = service_of(path).filter(|name| {
                let found = now.get_symbol(name);
                found.is_some_and(|node| node.symbol_path == *name)
            });
            if let Some(service) = service {
                seeds.insert(service);
                continue;
            }
            let is_for_people = change.as_ref().is_some_and(|change| change.is_for_people);
            let Some(change) = change.filter(|_| !is_for_people) else {
                self.not_source(path, is_for_people, now, &mut seeds);
                continue;
            };
            if !now.reads(path, file.is_there) {
                self.reasons
                    .push(format!("{path} is source that is not read here"));
                continue;
            }
            before.insert(path.to_string(), was);
            needs_old |= change.resolved || !change.gone.is_empty() || !file.is_there;
            let FileChange {
                now: here,
                gone: went,
                names: named,
                loose,
                bodies: here_only_bodies,
                ..
            } = change;
            if let Some(line) = loose.filter(|_| here.is_empty() && went.is_empty()) {
                self.reasons
                    .push(format!("{path} has code in no symbol, '{}'", shown(&line)));
            }
            let is_hook =
                |key: &&String| path.ends_with("conftest.py") && key.contains("::pytest_");
            if let Some(hook) = here.iter().chain(&went).find(is_hook) {
                self.reasons
                    .push(format!("{hook} is run by pytest for every test"));
            }
            if ran.is_some() {
                let in_bodies = here.iter().all(|key| here_only_bodies.contains_key(key));
                if in_bodies && !here.is_empty() && went.is_empty() && named.is_empty() {
                    recorded.insert(path);
                }
                only_bodies.extend(here_only_bodies.keys().cloned());
                let here = here_only_bodies.into_iter();
                bodies.extend(here.map(|(key, lines)| Body {
                    key,
                    file: path,
                    lines,
                }));
            }
            seeds.extend(here.into_iter().filter(|key| !only_bodies.contains(key)));
            gone.extend(went);
            names.extend(named.into_iter().map(|(words, line)| (words, path, line)));
        }

        let old = needs_old.then(|| now.as_it_was(&self.root, &before));
        let old = old.transpose().map_err(|e| e.to_string())?;
        if let Some(old) = &old {
            self.services.provide(&self.root, old);
        }
        if let Some(old) = &old {
            let differs = now.differs_from(old).into_iter();
            // One that uses something else because its own text says so.
            seeds.extend(differs.filter(|key| !only_bodies.contains(key)));
        }
        for (words, path, line) in names {
            let here = now.symbols_named(&words);
            let there = old
                .as_ref()
                .map_or(Vec::new(), |old| old.symbols_named(&words));
            if !here.is_empty() || !there.is_empty() {
                seeds.extend(here);
                gone.extend(there);
                continue;
            }
            let all = now.symbols_of_file(path);
            if all.is_empty() {
                self.reasons.push(format!(
                    "nothing says who uses '{}' in {path}",
                    shown(&line)
                ));
            }
            seeds.extend(all);
        }

        let files = changed.iter().map(|file| file.path.as_str());
        let files: Vec<&str> = files.filter(|path| !recorded.contains(path)).collect();
        self.tests = now.tests_to_run(seeds.iter().map(String::as_str), &files);
        if let Some(old) = &old {
            let tests = old.tests_reaching(gone.iter().map(String::as_str));
            let is_test = |key: &String| {
                now.get_symbol(key)
                    .is_some_and(|n| n.symbol_path == *key && n.kind == "test")
            };
            self.tests.extend(tests.into_iter().filter(is_test));
        }
        if let Some((ran, of)) = ran {
            let came_or_went = |file: &Changed| file.was.is_none() || !file.is_there;
            let files = changed
                .iter()
                .map(|file| (file.path.as_str(), came_or_went(file)));
            let mut files: Vec<(&str, bool)> = files.collect();
            let every = now.test_symbol_paths();
            self.tests
                .extend(ran.in_question(&bodies, &files, every.iter()));
            // What others changed since the recording is not what was asked about.
            bodies.retain(|body| of.symbols.contains(&body.key));
            files.retain(|(path, _)| of.files.iter().any(|file| file == path));
            self.seen = ran.seen_with(&bodies, &files);
            self.asked = only_bodies;
            return Ok(());
        }

        let keys: Vec<&str> = seeds.iter().map(String::as_str).collect();
        for one in now.untested(&keys) {
            let key = one.symbol;
            let file = now.file_of_key(key).unwrap_or_default();
            // A bean that a test loads by its name, or source that is a test's data.
            if AstIndex::is_for_tests(&file) {
                self.reasons.push(format!(
                    "{key} is there for tests, and nothing leads from it to one"
                ));
            } else {
                self.untested.push(key.to_string());
                if !one.is_certain {
                    self.unled.push(key.to_string());
                }
            }
        }
        seeds.extend(gone);
        self.symbols = seeds;
        Ok(())
    }

    /// A file that there is no parser for, or a source in which only what is written
    /// `for_people` is different.
    fn not_source(
        &mut self,
        path: &str,
        for_people: bool,
        now: &AstIndex,
        seeds: &mut BTreeSet<String>,
    ) {
        let is_data = AstIndex::is_for_tests(path);
        let is_resource = is_resource(path);
        let is_text = for_people || is_documentation(path);
        if !is_text && !is_data && !is_resource {
            self.reasons.push(format!(
                "{path} can be read by the build or by anything in it"
            ));
            return;
        }
        let who = now.symbols_that_name(path, for_people || is_text && !is_resource);
        let is_unread = is_text && who.symbols.is_empty();
        seeds.extend(who.symbols);
        if who.is_named {
            return;
        }
        if is_unread {
            self.unread.push(path.to_string());
        } else if is_text {
        } else if is_data {
            self.reasons
                .push(format!("{path} is data of a test, and nothing names it"));
        } else {
            self.reasons.push(format!(
                "{path} can be read by the build or by anything in it, and nothing names it"
            ));
        }
    }

    /// What an agent gets.
    pub fn answer(&self) -> Value {
        let lists: [(&str, Vec<&String>, usize); 8] = [
            ("changed_files", self.files.iter().collect(), NAMED),
            ("changed_symbols", self.symbols.iter().collect(), NAMED),
            (
                "run_everything_because",
                self.reasons.iter().collect(),
                NAMED,
            ),
            ("affected_tests", self.tests.iter().collect(), NAMED),
            ("commands", self.commands.iter().collect(), COMMANDS),
            (
                "tests_without_a_command",
                self.by_hand.iter().collect(),
                NAMED,
            ),
            (
                "changed_and_untested",
                self.untested.iter().collect(),
                NAMED,
            ),
            (
                "assumed_not_read_by_a_test",
                self.unread.iter().collect(),
                NAMED,
            ),
        ];
        let mut answer = json!({
            "since": self.since,
            "changed_symbols_total": self.symbols.len(),
            "run_everything": !self.reasons.is_empty(),
            "affected_tests_total": self.tests.len(),
            "tests_in_project": self.total,
        });
        for (name, all, most) in lists {
            // Commands that are missing without a word are tests that nobody runs.
            if all.len() > most {
                answer["shown_in_part"][name] = json!(all.len());
            }
            answer[name] = json!(&all[..all.len().min(most)]);
        }
        if !self.why_by_hand.is_empty() {
            answer["without_a_command_because"] = json!(self.why_by_hand);
        }
        match &self.recorded {
            Some(Recorded::Used {
                at,
                left_out,
                added,
            }) => {
                answer["recording"] =
                    json!({"at": at, "tests_left_out": left_out, "tests_added": added});
            }
            Some(Recorded::NotUsed(why)) => answer["recording"] = json!({"not_used": why}),
            None => {}
        }
        answer
    }
}

/// A line of a file for a message.
fn shown(line: &str) -> String {
    let line: String = line.chars().filter(|c| !c.is_control()).take(80).collect();
    line.trim().to_string()
}

/// Source that the build runs, or a runner before all tests.
fn is_build_code(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let config = name
        .rsplit_once('.')
        .is_some_and(|(before, _)| before.ends_with(".config"));
    config
        || matches!(
            name,
            "build.rs" | "setup.py" | "noxfile.py" | "sitecustomize.py"
        )
}

/// The type that a service file of the program is for, as a symbol.
fn service_of(path: &str) -> Option<String> {
    let path = format!("/{path}");
    let (_, name) = path.split_once("/src/main/resources/META-INF/services/")?;
    Some(name.replace('$', "."))
}

/// What a class path brings to the code of a program, and only to what asks for it by its name. A
/// framework looks for the others by names of its own, whether somebody else says them or not.
fn is_resource(path: &str) -> bool {
    let Some((_, inside)) = format!("/{path}")
        .split_once("/src/main/resources/")
        .map(|(before, inside)| (before.len(), inside.to_string()))
    else {
        return false;
    };
    let name = inside.rsplit('/').next().unwrap_or(&inside);
    const BY_THEMSELVES: [&str; 12] = [
        "application",
        "banner",
        "beans",
        "bootstrap",
        "data",
        "ehcache",
        "hibernate",
        "import",
        "log4j",
        "logback",
        "persistence",
        "schema",
    ];
    let is_found = BY_THEMSELVES.iter().any(|start| name.starts_with(start))
        || [".properties", ".sql", ".xsd"]
            .iter()
            .any(|end| name.ends_with(end));
    !is_found && !inside.starts_with("META-INF/")
}

/// What is there for people and for services, and not for the program.
fn is_documentation(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let ext = ext.to_ascii_lowercase();
    let mut directories: Vec<&str> = path.split('/').collect();
    directories.pop();
    // A module can be called `gate-docs` and have code in it as any other. What is in `tests/docs`
    // is data of a test, and so is a fixture of the documents.
    let is_docs = |name: &&str| {
        matches!(*name, "doc" | "docs" | "documentation" | "docbkx") || name.ends_with("-docs")
    };
    let is_in_docs = directories.iter().position(is_docs).is_some_and(|at| {
        let has = |names: &[&str]| directories.iter().any(|name| names.contains(name));
        let mut above = directories[..at].iter();
        !has(&["main", "test", "testdata", "fixtures"])
            && !above.any(|name| AstIndex::is_directory_of_tests(name))
    });
    let is_page = matches!(
        ext.as_str(),
        "html" | "htm" | "css" | "txt" | "xml" | "json" | "yml" | "yaml" | "csv" | "puml" | "mmd"
    ) && !matches!(
        name,
        "pom.xml" | "build.xml" | "package.json" | "tsconfig.json"
    );
    let is_plain = matches!(ext.as_str(), "" | "txt")
        && (stem.starts_with("llms")
            || matches!(
                stem,
                "AUTHORS"
                    | "CHANGELOG"
                    | "CHANGES"
                    | "CODEOWNERS"
                    | "CONTRIBUTING"
                    | "CONTRIBUTORS"
                    | "COPYING"
                    | "HISTORY"
                    | "LICENSE"
                    | "NOTICE"
                    | "README"
            ));
    let is_for_people = matches!(
        ext.as_str(),
        "md" | "markdown" | "rst" | "adoc" | "png" | "jpg" | "jpeg" | "gif" | "svg" | "ico" | "pdf"
    ) || is_plain
        || (is_in_docs && is_page)
        || is_for_a_tool(name, &ext);
    // What services, editors and agents have in a repository. `.cargo` and `.mvn` are the
    // build's, so it is not enough that a directory is hidden.
    const NOT_THE_PROJECT: [&str; 11] = [
        ".github",
        ".gitlab",
        ".circleci",
        ".devcontainer",
        ".vscode",
        ".idea",
        ".claude",
        ".cursor",
        ".gemini",
        ".agents",
        ".windsurf",
    ];
    let first = path.split_once('/').map_or("", |(first, _)| first);
    // `CLI-SPEC.md` and `build-and-test.md` are no tests for their names, and what is in
    // `docs/spec` is not for tests either.
    let is_data = !is_in_docs
        && directories
            .iter()
            .any(|name| AstIndex::is_directory_of_tests(name));
    (is_for_people && !is_data) || NOT_THE_PROJECT.contains(&first)
}

/// What only a tool reads that says something about the code, or an editor or git. A build can
/// fail for it, and no test does.
fn is_for_a_tool(name: &str, ext: &str) -> bool {
    const ANALYSE: [&str; 6] = [
        "checkstyle",
        "detekt",
        "findbugs",
        "findsecbugs",
        "pmd",
        "spotbugs",
    ];
    let lower = name.to_ascii_lowercase();
    (matches!(ext, "xml" | "txt" | "yml" | "yaml")
        && ANALYSE.iter().any(|tool| lower.starts_with(tool)))
        || (name.starts_with('.') && name.ends_with("ignore"))
        || matches!(
            name,
            ".editorconfig" | ".gitattributes" | ".mailmap" | ".pre-commit-config.yaml"
        )
}

/// The files that a commit has another version of, and those that git does not know yet.
pub fn differences(root: &Path, base: &str) -> Result<(Vec<String>, Vec<String>), String> {
    let (new, changed): (Vec<Changed>, Vec<Changed>) = changed_files(root, base)?
        .into_iter()
        .partition(|file| file.was.is_none() && file.is_there);
    let paths = |files: Vec<Changed>| files.into_iter().map(|file| file.path).collect();
    Ok((paths(changed), paths(new)))
}

/// The files that are different from those in a commit, and those that git does not know yet.
fn changed_files(root: &Path, base: &str) -> Result<Vec<Changed>, String> {
    let args = [
        "diff",
        "--raw",
        "-z",
        "--no-renames",
        "--no-abbrev",
        "--no-ext-diff",
        base,
        "--",
    ];
    let out = git(root, &args)?;
    let mut parts = out.split('\0');
    let mut files = Vec::new();
    while let Some(head) = parts.next().filter(|head| !head.is_empty()) {
        let path = parts.next().ok_or("git gave half an answer")?.to_string();
        // ":100644 100644 <id> <id> M"
        let head: Vec<&str> = head.trim_start_matches(':').split(' ').collect();
        let [before, after, was, _, _] = head[..] else {
            return Err("git gave an answer that is not known here".to_string());
        };
        let is_regular = |mode: &str| matches!(mode, "000000" | "100644" | "100755");
        let is_file = is_regular(before) && is_regular(after);
        files.push(Changed {
            path,
            was: (is_file && before != "000000").then(|| was.to_string()),
            is_there: after != "000000",
            is_file,
        });
    }
    let new = git(root, &["ls-files", "-o", "--exclude-standard", "-z"])?;
    for path in new.split('\0').filter(|path| !path.is_empty()) {
        if path.starts_with(".axiom/") || path.contains("/.axiom/") {
            continue;
        }
        let meta = std::fs::symlink_metadata(root.join(path));
        files.push(Changed {
            path: path.to_string(),
            was: None,
            is_there: true,
            is_file: meta.is_ok_and(|meta| meta.is_file()),
        });
    }
    Ok(files)
}
