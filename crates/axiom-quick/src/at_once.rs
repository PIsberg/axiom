//! Compiles what changed since a build was kept, and runs tests with it.

use crate::class_file::{ClassFile, Difference, annotations_in, packages_in};
use crate::kept::{Entry, Kept, Module, Output, Source, Stamp, Store, digest, files_below};
use crate::runner::{Ran, Runner};
use crate::tools::{self, Compiler};
use crate::tree::{Tree, is_source};
use crate::uses::{Place, Uses};
use crate::watched::tail_of;
use crate::{Answer, By, Plan, Project, Wanted, target};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Annotations that only the compiler itself and a runner of tests ask for.
const NEUTRAL: [&str; 27] = [
    "Override",
    "Deprecated",
    "SuppressWarnings",
    "SafeVarargs",
    "FunctionalInterface",
    "Test",
    "Before",
    "BeforeClass",
    "BeforeEach",
    "BeforeAll",
    "After",
    "AfterClass",
    "AfterEach",
    "AfterAll",
    "Ignore",
    "Disabled",
    "DisplayName",
    "Nested",
    "Tag",
    "Order",
    "Timeout",
    "TempDir",
    "RepeatedTest",
    "ParameterizedTest",
    "ValueSource",
    "MethodSource",
    "TestFactory",
];

/// How often what was compiled can change something for the next. It takes two or three times.
const ROUNDS: usize = 12;

/// Other options that make classes which look like these. `--release` hides what is inside of the
/// JDK, and `-parameters` does not show where no method has one.
fn others_like(flags: &[String]) -> Vec<Vec<String>> {
    let mut all = vec![flags.to_vec()];
    if let [release, version, rest @ ..] = flags
        && release == "--release"
    {
        let mut other: Vec<String> = ["-source", version, "-target", version]
            .map(str::to_string)
            .to_vec();
        other.extend(rest.iter().cloned());
        all.push(other);
    }
    let name = "-parameters".to_string();
    for n in 0..all.len() {
        let mut other = all[n].clone();
        match other.iter().position(|flag| *flag == name) {
            Some(at) => drop(other.remove(at)),
            None => other.push(name.clone()),
        }
        all.push(other);
    }
    all.split_off(1)
}

/// What is different in one directory of classes.
#[derive(Default)]
struct Work {
    /// Source that is new or another one.
    changed: BTreeMap<String, String>,
    gone: BTreeSet<String>,
    /// Source that has to be compiled for something else.
    stale: BTreeSet<String>,
    /// What was compiled, with its classes.
    done: BTreeMap<String, BTreeSet<String>>,
    /// Classes of before that are not there any more.
    hidden: BTreeSet<String>,
}

struct Bench<'a> {
    store: &'a Store,
    kept: &'a mut Kept,
    compiler: Compiler,
    scratch: &'a Path,
    asked: usize,
    work: BTreeMap<String, Work>,
    uses: Option<Uses>,
    /// Source that makes the same classes here as in the build.
    proven: BTreeSet<Place>,
    /// Whether the hidden classes are out of sight now.
    is_hidden: bool,
}

/// The place of a class that is in no source.
const OF_A_TOOL: &str = "";

type Said = Result<(), String>;
/// How many classes are worth a JVM of their own, which takes half a second to start.
const FOR_A_JVM: usize = 4;

/// What there is to do before the tests can run, and where they run.
struct Ready {
    store: Store,
    kept: Kept,
    /// By the directory with their classes.
    by_module: BTreeMap<String, Vec<Wanted>>,
    left_out: BTreeMap<String, String>,
    work: BTreeMap<String, Work>,
    copies: Copies,
}

fn wrong(e: std::io::Error) -> String {
    format!("nothing of it can be kept: {e}")
}

/// What a build can pass over a test for, beside the files that say how it is built.
pub(crate) fn not_run_for(project: &Project, file: &str) -> String {
    let mut all = project.given.unwrap_or("").as_bytes().to_vec();
    all.push(0);
    all.extend(std::fs::read(project.root.join(file)).unwrap_or_default());
    digest(&all)
}

/// Looks whether this can be done without the build. Nothing is written.
fn ready(project: &Project, tree: &Tree, wanted: &[Wanted]) -> Result<Ready, String> {
    let root = project.root.to_string_lossy().into_owned();
    if !Store::above(project.root).is_dir() {
        return Err("no build was kept yet".to_string());
    }
    let store = Store::open(project.root, project.build).map_err(wrong)?;
    let kept = store.load(&root).ok_or("no build was kept yet")?;
    if let Some(file) = first_difference(&kept.build_files, &tree.build_files()) {
        return Err(format!(
            "{file} is another one than in the build that was kept"
        ));
    }

    let mut left_out = BTreeMap::new();
    let mut by_module: BTreeMap<String, Vec<Wanted>> = BTreeMap::new();
    for one in wanted {
        match kept.not_run.get(&one.file) {
            Some(was) if *was == not_run_for(project, &one.file) => {
                let why = "the build that was kept did not run it either";
                left_out.insert(one.class.clone(), why.to_string());
                continue;
            }
            Some(_) => {
                return Err(format!(
                    "{} was not run by the build that was kept, and it or the command is another one",
                    one.file
                ));
            }
            None => {}
        }
        let of = tree.module_of(&one.file);
        let is_in = |(_, output): &(&String, &Output)| {
            let is_below = |root: &String| one.file.starts_with(root.as_str());
            output.sources.contains_key(&one.file)
                || (of == Some(output.module.as_str()) && output.roots.iter().any(is_below))
        };
        let place = kept.outputs.iter().find(is_in).map(|(at, _)| at.clone());
        let place = place.ok_or_else(|| format!("{} was in no build that was kept", one.file))?;
        if !kept.modules.contains_key(&place) {
            return Err(format!("no build that was kept ran tests of {place}"));
        }
        let text = std::fs::read_to_string(project.root.join(&one.file)).unwrap_or_default();
        if target::is_read_by(&text) {
            let why = "it can read target, which only the build writes to";
            left_out.insert(one.class.clone(), why.to_string());
            continue;
        }
        by_module.entry(place).or_default().push(one.clone());
    }
    for module in by_module
        .keys()
        .flat_map(|name| kept.modules[name].all.values())
    {
        if !tools::java_of(&module.jvm.home).is_file() {
            return Err(format!("there is no JVM in {} any more", module.jvm.home));
        }
        for entry in module.path.iter().chain(&module.behind) {
            if let Entry::Jar(jar, stamp) = entry
                && Stamp::of(Path::new(jar)).as_ref() != Some(stamp)
            {
                return Err(format!(
                    "{jar} is another one than in the build that was kept"
                ));
            }
        }
    }
    let (work, copies) = differences(tree, &kept)?;
    Ok(Ready {
        store,
        kept,
        by_module,
        left_out,
        work,
        copies,
    })
}

pub(crate) fn plan(project: &Project, wanted: &[Wanted]) -> Result<Plan, String> {
    let tree = Tree::of(project.root, project.files);
    let ready = ready(project, &tree, wanted)?;
    let mut plan = Plan {
        left_out: ready.left_out,
        ..Plan::default()
    };
    for work in ready.work.values() {
        plan.compile
            .extend(work.changed.keys().chain(&work.stale).cloned());
        plan.gone.extend(work.gone.iter().cloned());
    }
    let copies = ready.copies.into_iter();
    plan.copy
        .extend(copies.map(|(at, name, _)| format!("{at}/{name}")));
    let tests = ready.by_module.into_iter();
    let classes = |all: Vec<Wanted>| all.into_iter().map(|one| one.class).collect();
    let module = |tests: &String| ready.kept.outputs[tests].module.clone();
    plan.tests = tests
        .map(|(tests, all)| (module(&tests), classes(all)))
        .collect();
    Ok(plan)
}

pub(crate) fn run(project: &Project, wanted: &[Wanted]) -> Result<Answer, String> {
    let started = Instant::now();
    let tree = Tree::of(project.root, project.files);
    let Ready {
        store,
        mut kept,
        by_module,
        left_out,
        work,
        copies,
    } = ready(project, &tree, wanted)?;
    let mut answer = Answer::of(By::Quick);
    answer.left_out = left_out;
    answer.not_checked = kept.refuses.clone();
    answer.build_seconds = Some(kept.seconds);

    let is_work =
        |work: &Work| !(work.changed.is_empty() && work.gone.is_empty() && work.stale.is_empty());
    let jar = tools::jar(project.root)?;
    let scratch = tempfile::tempdir().map_err(wrong)?;
    if work.values().any(is_work) {
        let name = by_module.keys().next().or(kept.modules.keys().next());
        let first = name.and_then(|name| kept.modules[name].all.values().next());
        let home = first.map(|module| module.jvm.home.clone());
        let home = home.ok_or("no JVM was kept")?;
        let compiler = Compiler::start(&home, &jar, scratch.path(), project.timeout)?;
        let mut bench = Bench {
            store: &store,
            kept: &mut kept,
            compiler,
            scratch: scratch.path(),
            asked: 0,
            work,
            uses: None,
            proven: BTreeSet::new(),
            is_hidden: false,
        };
        let done = bench.compile_all();
        bench.hide(false)?;
        answer.did_not_compile = done?;
        answer.compiled = bench.keep(&answer.did_not_compile)?;
    }
    if !copies.is_empty() {
        store.is_changing().map_err(wrong)?;
        for (output, name, from) in &copies {
            let to = store.classes(output).join(name);
            let copies = &mut kept.outputs.entry(output.clone()).or_default().copies;
            match from {
                Some(from) => {
                    std::fs::create_dir_all(to.parent().unwrap_or(&to)).map_err(wrong)?;
                    std::fs::copy(project.root.join(from), &to).map_err(wrong)?;
                    copies.insert(name.clone(), Some(from.clone()));
                }
                None => {
                    std::fs::remove_file(&to).map_err(wrong)?;
                    copies.remove(name);
                }
            }
        }
        kept.data = tree.data_of(&kept);
        store.save(&mut kept).map_err(wrong)?;
    }

    let of_module = by_module.iter().flat_map(|(name, wanted)| {
        let all = kept.modules[name].all.values();
        all.map(move |module| (name, module, wanted))
    });
    // By their names for JUnit, all tests that are in the classes, and those that ran.
    let mut tests: BTreeMap<&String, BTreeSet<String>> = BTreeMap::new();
    let mut theirs: BTreeSet<String> = BTreeSet::new();
    for (run, (name, module, wanted)) in of_module.enumerate() {
        let is_broken = |entry: &Entry| matches!(entry, Entry::Output(output) if answer.did_not_compile.contains_key(output));
        if module.path.iter().any(is_broken) {
            continue;
        }
        let runner = Runner {
            project,
            store: &store,
            module,
            jar: &jar,
            is_whole: kept.modules[name].is_whole,
        };
        // A run by tags has nothing to do for most classes, and a JVM for each costs half a second.
        let is_by_tag = module.jvm.settings.contains_key("groups");
        let wanted = match is_by_tag && module.is_apart && wanted.len() > 1 {
            true => runner.with_tests(wanted, &scratch.path().join(format!("find-{run}")))?,
            false => wanted.clone(),
        };
        // Who gets a JVM of their own in the build can count on it. The others share one, or as
        // many as the build has side by side, where that is worth the start of another.
        let parts = match module.is_apart {
            true => wanted.len(),
            false => module.forks.min(wanted.len().div_ceil(FOR_A_JVM)),
        };
        let part = |n: usize| {
            let wanted = wanted.iter().skip(n).step_by(parts).cloned();
            let wanted: Vec<Wanted> = wanted.collect();
            runner.run(&wanted, &scratch.path().join(format!("run-{run}-{n}")))
        };
        let pool = rayon::ThreadPoolBuilder::new().num_threads(module.forks.max(1));
        let pool = pool.build().map_err(|e| e.to_string())?;
        let ran: Vec<Result<Ran, String>> =
            pool.install(|| (0..parts).into_par_iter().map(part).collect());
        for ran in ran {
            let ran = ran?;
            answer.output += &ran.output;
            answer.add(ran.cases);
            tests.entry(name).or_default().extend(ran.tests);
            theirs.extend(ran.theirs);
            answer.unfinished = answer.unfinished.or(ran.unfinished);
        }
    }
    answer.succeeded = answer.did_not_compile.is_empty() && answer.failed.is_empty();
    // Red is red. Green is not known where the build may have another run of these tests.
    if answer.succeeded && by_module.keys().any(|name| kept.modules[name].is_cut) {
        return Err("only a build that ended with a red test was kept".to_string());
    }
    let mut why = None;
    for (name, mut tests) in tests {
        let Some(runs) = kept.modules.get_mut(name).filter(|_| answer.succeeded) else {
            continue;
        };
        tests.retain(|test| !theirs.contains(test) && !runs.for_nobody.contains(test));
        if let Some(test) = tests.first() {
            why = Some(format!(
                "{test} has a tag, and no run of the tests with that tag was seen"
            ));
            runs.asked.extend(tests);
        }
    }
    if let Some(why) = why {
        store.save(&mut kept).map_err(wrong)?;
        return Err(why);
    }
    answer.seconds = started.elapsed().as_secs_f64();
    Ok(answer)
}

fn first_difference<'a>(
    these: &'a BTreeMap<String, String>,
    those: &'a BTreeMap<String, String>,
) -> Option<&'a String> {
    let mut all = these.keys().chain(those.keys());
    all.find(|name| these.get(*name) != those.get(*name))
}

/// A file to copy into a directory of classes, by its name there, or to take out of it.
type Copies = Vec<(String, String, Option<String>)>;

/// What changed since the build, or why this cannot do anything about it.
fn differences(tree: &Tree, kept: &Kept) -> Result<(BTreeMap<String, Work>, Copies), String> {
    let mut all = BTreeMap::new();
    for (at, output) in &kept.outputs {
        let mut work = Work {
            stale: output.stale.clone(),
            ..Work::default()
        };
        let below = output
            .roots
            .iter()
            .flat_map(|root| tree.below(root, &output.module));
        let now = tree.read(
            below
                .filter(|path| is_source(path))
                .chain(output.sources.keys()),
        );
        for (path, bytes) in now {
            let text = String::from_utf8(bytes).map_err(|_| format!("{path} is not in UTF-8"))?;
            let was = output.sources.get(&path);
            if was.is_none_or(|was| was.text.as_ref() != Some(&text)) {
                work.changed.insert(path, text);
            }
        }
        let is_gone = |path: &&String| !tree.root.join(path).is_file();
        work.gone = output.sources.keys().filter(is_gone).cloned().collect();
        work.stale
            .retain(|path| !work.changed.contains_key(path) && !work.gone.contains(path));
        let mut touched = work.changed.keys().chain(&work.gone).chain(&work.stale);
        if let Some(one) = touched.clone().find(|path| !path.ends_with(".java")) {
            return Err(format!("{one} is not Java"));
        }
        let of_a_tool = |path: &String| {
            let was = output
                .sources
                .get(path)
                .and_then(|source| source.text.as_deref());
            let is = work.changed.get(path).map(String::as_str);
            let texts = [was, is].into_iter().flatten();
            texts
                .flat_map(annotations_in)
                .find(|name| !NEUTRAL.contains(&name.as_str()))
        };
        if let Some(made) = &output.made
            && let Some((path, name)) = touched.find_map(|path| Some((path, of_a_tool(path)?)))
        {
            return Err(format!(
                "{path} has @{name}, and {made} in {at} is of no source, so that a tool can make something of it"
            ));
        }
        all.insert(at.clone(), work);
    }

    let mut copies = Copies::new();
    let now = tree.data_of(kept);
    for (module, now) in &now {
        let none = BTreeMap::new();
        let was = kept.data.get(module).unwrap_or(&none);
        let paths: BTreeSet<&String> = was.keys().chain(now.keys()).collect();
        for path in paths
            .into_iter()
            .filter(|path| was.get(*path) != now.get(*path))
        {
            let before = copies.len();
            for (at, output) in &kept.outputs {
                let of_it = output
                    .copies
                    .iter()
                    .filter(|(_, from)| from.as_ref() == Some(path));
                let mut names: Vec<String> = of_it.map(|(name, _)| name.clone()).collect();
                if names.is_empty() && !was.contains_key(path) {
                    let root = output
                        .copied_from
                        .iter()
                        .find(|root| path.starts_with(root.as_str()));
                    names.extend(root.map(|root| path[root.len()..].to_string()));
                }
                let from = now.contains_key(path).then(|| path.clone());
                copies.extend(
                    names
                        .into_iter()
                        .map(|name| (at.clone(), name, from.clone())),
                );
            }
            if copies.len() == before {
                return Err(format!(
                    "{path} changed, and what the build makes of it is not known"
                ));
            }
        }
    }
    Ok((all, copies))
}

impl Bench<'_> {
    /// Where the new classes of a directory are until all is well.
    fn new_classes(&self, output: &str) -> PathBuf {
        self.scratch
            .join("new")
            .join(&digest(output.as_bytes())[..16])
    }

    /// Takes the classes that are gone out of sight of the compiler, or puts them back.
    fn hide(&mut self, is_hidden: bool) -> Said {
        let any = self.work.values().any(|work| !work.hidden.is_empty());
        if self.is_hidden == is_hidden || !any {
            return Ok(());
        }
        let failed = |e: std::io::Error| format!("a class that is gone cannot be hidden: {e}");
        self.store.is_changing().map_err(failed)?;
        for (output, work) in &self.work {
            let classes = self.store.classes(output);
            for name in &work.hidden {
                let (there, away) = (classes.join(name), classes.join(format!("{name}.hidden")));
                let (from, to) = if is_hidden {
                    (there, away)
                } else {
                    (away, there)
                };
                if from.exists() {
                    std::fs::rename(from, to).map_err(failed)?;
                }
            }
        }
        self.is_hidden = is_hidden;
        Ok(())
    }

    /// The class path for one directory: what its tests have, without tests for what is none.
    fn path_of(&self, output: &str, is_new: bool) -> String {
        let is_it = |entry: &Entry| matches!(entry, Entry::Output(one) if one == output);
        let first = |module: &Module| module.path.first().is_some_and(is_it);
        let has = |module: &&Module| module.path.iter().any(is_it);
        let modules = || self.kept.runs().filter(has);
        let own = modules().find(|module| first(module));
        let tests: BTreeSet<&String> = (self.kept.runs())
            .filter_map(|module| match module.path.first() {
                Some(Entry::Output(first)) if own.is_none() => Some(first),
                _ => None,
            })
            .collect();
        let mut path: Vec<PathBuf> = Vec::new();
        let all: Vec<&Module> = match own {
            Some(own) => vec![own],
            None => modules().collect(),
        };
        for entry in all.into_iter().flat_map(|module| &module.path) {
            let here = match entry {
                Entry::Output(one) if tests.contains(one) => continue,
                Entry::Output(one) if is_new => {
                    vec![self.new_classes(one), self.store.classes(one)]
                }
                Entry::Output(one) => vec![self.store.classes(one)],
                Entry::Jar(jar, _) => vec![PathBuf::from(jar)],
            };
            path.extend(here);
        }
        let mut seen = BTreeSet::new();
        path.retain(|one| seen.insert(one.clone()));
        let path = std::env::join_paths(path).unwrap_or_default();
        path.to_string_lossy().into_owned()
    }

    fn compile(
        &mut self,
        output: &str,
        sources: &BTreeMap<String, String>,
        into: &Path,
        is_new: bool,
        flags: &[String],
    ) -> Result<(bool, String), String> {
        self.hide(is_new)?;
        self.asked += 1;
        let failed = |e: std::io::Error| format!("the source cannot be handed to a compiler: {e}");
        let from = self.scratch.join(format!("from{}", self.asked));
        let empty = self.scratch.join("empty");
        for directory in [into, &empty] {
            std::fs::create_dir_all(directory).map_err(failed)?;
        }
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let mut arguments: Vec<String> = flags.to_vec();
        let fixed = [
            "-proc:none",
            "-implicit:none",
            "-nowarn",
            "-encoding",
            "UTF-8",
        ];
        arguments.extend(fixed.map(str::to_string));
        arguments.extend(["-d".to_string(), text(into)]);
        arguments.extend(["-sourcepath".to_string(), text(&empty)]);
        arguments.extend(["-cp".to_string(), self.path_of(output, is_new)]);
        for (path, source) in sources {
            let to = from.join(path);
            std::fs::create_dir_all(to.parent().unwrap_or(&from)).map_err(failed)?;
            std::fs::write(&to, source).map_err(failed)?;
            arguments.push(text(&to));
        }
        let (is_done, said) = self.compiler.compile(&arguments)?;
        let prefix = format!("{}{}", text(&from), std::path::MAIN_SEPARATOR);
        let line = |line: &str| match line.strip_prefix(&prefix) {
            Some(rest) => {
                let (path, rest) = rest.split_once(".java").unwrap_or((rest, ""));
                format!("{}.java{rest}", path.replace('\\', "/"))
            }
            None => line.to_string(),
        };
        let said: Vec<String> = said.lines().map(line).collect();
        Ok((is_done, said.join("\n")))
    }

    /// Makes sure that what is compiled here is what the build makes of it, by its last version.
    fn prove(&mut self, output: &str, sources: &BTreeSet<String>) -> Said {
        let of = &self.kept.outputs[output];
        let is_open = |path: &&String| {
            let place = (output.to_string(), path.to_string());
            of.sources
                .get(*path)
                .is_some_and(|source| !source.is_proven)
                && !self.proven.contains(&place)
        };
        let mut open: BTreeMap<String, String> = BTreeMap::new();
        for path in sources.iter().filter(is_open) {
            if of.stale.contains(path) {
                return Err(format!(
                    "{path} was compiled with classes that are not there any more"
                ));
            }
            let text = of.sources[path].text.clone();
            open.insert(
                path.clone(),
                text.ok_or_else(|| format!("{path} was not in UTF-8"))?,
            );
        }
        if open.is_empty() {
            return Ok(());
        }
        let flags = of
            .flags
            .clone()
            .ok_or_else(|| format!("{output} had no class"))?;
        let is_first = !of.sources.iter().any(|(path, source)| {
            source.is_proven || self.proven.contains(&(output.to_string(), path.clone()))
        });
        let mut why = self.is_as_built(output, &open, &flags)?.err();
        if why.is_some() && is_first {
            for other in others_like(&flags) {
                if self.is_as_built(output, &open, &other)?.is_ok() {
                    if let Some(output) = self.kept.outputs.get_mut(output) {
                        output.flags = Some(other);
                    }
                    why = None;
                    break;
                }
            }
        }
        if let Some(why) = why {
            return Err(why);
        }
        let places = open.into_keys().map(|path| (output.to_string(), path));
        self.proven.extend(places);
        Ok(())
    }

    /// Compiles source of before, with what there was before, and compares the classes with those
    /// of the build. The inner error is how they differ.
    fn is_as_built(
        &mut self,
        output: &str,
        open: &BTreeMap<String, String>,
        flags: &[String],
    ) -> Result<Said, String> {
        let into = self.scratch.join(format!("was{}", self.asked));
        let (is_done, said) = self.compile(output, open, &into, false, flags)?;
        if !is_done {
            let line = said.lines().next().unwrap_or("");
            return Ok(Err(format!(
                "the compiler alone does not compile what the build did: {line}"
            )));
        }
        let failed = |e: std::io::Error| format!("what was compiled cannot be read: {e}");
        let mut made: BTreeSet<String> = files_below(&into).map_err(failed)?.into_iter().collect();
        let of = &self.kept.outputs[output];
        let classes = self.store.classes(output);
        for path in open.keys() {
            for name in &of.sources[path].classes {
                let is_same = match [&classes, &into].map(|dir| std::fs::read(dir.join(name))) {
                    [Ok(was), Ok(is)] => was == is,
                    _ => false,
                };
                made.remove(name);
                if !is_same {
                    return Ok(Err(format!(
                        "the build makes another {name} of {path} than the compiler alone"
                    )));
                }
            }
        }
        Ok(match made.first() {
            Some(name) => Err(format!(
                "the compiler alone makes {name}, and the build does not"
            )),
            None => Ok(()),
        })
    }

    /// The class path that is known is that of the tests. Maven gives less of it to the compiler for
    /// what is no test, so a library that nothing there was using is a question for the build.
    fn is_in_sight(&self, output: &str, todo: &BTreeSet<String>) -> Said {
        let is_first = |module: &Module| matches!(module.path.first(), Some(Entry::Output(one)) if one == output);
        if self.kept.runs().any(is_first) {
            return Ok(());
        }
        let of = &self.kept.outputs[output];
        let changed = &self.work[output].changed;
        let text_of = |path: &String| of.sources.get(path).and_then(|one| one.text.as_deref());
        let mut known: Option<BTreeSet<String>> = None;
        for path in todo {
            let Some(text) = changed.get(path) else {
                continue;
            };
            let mut named = packages_in(text, false);
            let before = packages_in(text_of(path).unwrap_or(""), true);
            named.retain(|name| !before.contains(name));
            if named.is_empty() {
                continue;
            }
            let known = known.get_or_insert_with(|| {
                let old = of.sources.keys().filter_map(text_of);
                let all = old.flat_map(|text| packages_in(text, true));
                let new = changed.values().flat_map(|text| {
                    let name = text
                        .lines()
                        .find_map(|line| line.trim().strip_prefix("package "));
                    name.map(|name| name.trim_end_matches(';').trim().to_string())
                });
                all.chain(new).collect()
            });
            if let Some(name) = named.iter().find(|name| !known.contains(*name)) {
                return Err(format!(
                    "{path} is the first in {output} with something of {name}, and whether the build has that there is not known"
                ));
            }
        }
        Ok(())
    }

    /// Source of before with each annotation that is new in a file. What an annotation does is the
    /// business of whoever reads it, and that can be a part of the compiler: `@Getter` of Lombok
    /// makes a method. The last version of this file says nothing about that, and another one does.
    fn with_the_same_annotations(
        &self,
        output: &str,
        todo: &BTreeSet<String>,
    ) -> Result<BTreeSet<String>, String> {
        let of = &self.kept.outputs[output];
        let mut found = BTreeSet::new();
        for path in todo {
            let Some(text) = self.work[output].changed.get(path) else {
                continue;
            };
            let before = of
                .sources
                .get(path)
                .and_then(|source| source.text.as_deref());
            let before = annotations_in(before.unwrap_or(""));
            for name in annotations_in(text).difference(&before) {
                let is_of_junit = |line: &str| {
                    line.starts_with("import org.junit.") && line.ends_with(&format!(".{name};"))
                };
                if NEUTRAL.contains(&name.as_str())
                    || text.lines().any(|line| is_of_junit(line.trim()))
                {
                    continue;
                }
                let has_it = |(path, source): &(&String, &Source)| {
                    let text = source.text.as_deref().unwrap_or("");
                    !source.classes.is_empty()
                        && (source.is_proven || !of.stale.contains(*path))
                        && text.contains(name.as_str())
                        && annotations_in(text).contains(name)
                };
                let all = of.sources.iter().filter(has_it);
                let one = all.min_by_key(|(_, source)| source.text.as_ref().map(String::len));
                let (one, _) = one.ok_or_else(|| {
                    format!("{path} is the first with @{name}, and what the build makes of that is not known")
                })?;
                found.insert(one.clone());
            }
        }
        Ok(found)
    }

    /// Who uses what, as it was kept and with the source that is new.
    fn uses(&mut self) -> Result<&mut Uses, String> {
        if self.uses.is_none() {
            let was_hidden = self.is_hidden;
            self.hide(false)?;
            let mut uses = Uses::default();
            for (at, output) in &self.kept.outputs {
                let classes = self.store.classes(at);
                let read = |(path, source): (&String, &Source)| {
                    let read =
                        |name: &String| ClassFile::read(&std::fs::read(classes.join(name)).ok()?);
                    let found: Option<Vec<ClassFile>> = source.classes.iter().map(read).collect();
                    found.map(|found| (path.clone(), found))
                };
                let all: Option<Vec<(String, Vec<ClassFile>)>> =
                    output.sources.par_iter().map(read).collect();
                let all = all.ok_or("a class that was kept cannot be read")?;
                // What a tool made of some source is in none of them.
                if output.made.is_some() {
                    let known: BTreeSet<&String> = output
                        .sources
                        .values()
                        .flat_map(|source| &source.classes)
                        .collect();
                    let all = files_below(&classes).map_err(wrong)?;
                    let is_class =
                        |name: &&String| name.ends_with(".class") && !known.contains(*name);
                    for name in all.iter().filter(is_class) {
                        let bytes = std::fs::read(classes.join(name)).map_err(wrong)?;
                        let class = ClassFile::read(&bytes)
                            .ok_or("a class that was kept cannot be read")?;
                        uses.add(&(at.clone(), OF_A_TOOL.to_string()), "", &[&class]);
                    }
                }
                let changed = self.work.get(at).map(|work| &work.changed);
                for (path, found) in all {
                    let text = output.sources[&path].text.as_deref().unwrap_or("");
                    let place = (at.clone(), path);
                    uses.add(&place, text, &found.iter().collect::<Vec<_>>());
                    if let Some(text) = changed.and_then(|changed| changed.get(&place.1)) {
                        uses.add(&place, text, &[]);
                    }
                }
            }
            self.uses = Some(uses);
            self.hide(was_hidden)?;
        }
        Ok(self.uses.get_or_insert_default())
    }

    /// Compiles one directory until nobody in it is in doubt. What the compiler has against it
    /// comes back as the inner error.
    fn compile_one(&mut self, output: &str) -> Result<Said, String> {
        let work = &self.work[output];
        let mut todo: BTreeSet<String> = work.changed.keys().chain(&work.stale).cloned().collect();
        let old = &self.kept.outputs[output].sources;
        let mut hidden: BTreeSet<String> = work
            .gone
            .iter()
            .flat_map(|path| &old[path].classes)
            .cloned()
            .collect();
        // By the class: the source of it, and what it was and is.
        type Two = (String, Option<ClassFile>, Option<ClassFile>);
        let mut differences: BTreeMap<String, Two> = BTreeMap::new();
        let classes = self.store.classes(output);
        let new = self.new_classes(output);
        for name in &hidden {
            let was = std::fs::read(classes.join(name)).ok();
            let was = was.and_then(|bytes| ClassFile::read(&bytes));
            differences.insert(name.clone(), (String::new(), was, None));
        }
        let mut known: BTreeMap<String, ClassFile> = BTreeMap::new();
        for _ in 0..ROUNDS {
            self.is_in_sight(output, &todo)?;
            self.prove(output, &todo)?;
            let like_it = self.with_the_same_annotations(output, &todo)?;
            self.prove(output, &like_it)?;
            self.hide(false)?;
            if let Some(work) = self.work.get_mut(output) {
                work.hidden = hidden.clone();
            }
            let sources: BTreeMap<String, String> = todo
                .iter()
                .map(|path| {
                    let changed = self.work[output].changed.get(path);
                    let was = || self.kept.outputs[output].sources.get(path)?.text.as_ref();
                    Some((path.clone(), changed.or_else(was)?.clone()))
                })
                .collect::<Option<_>>()
                .ok_or("source that is no text")?;
            if !sources.is_empty() {
                let flags = self.flags_for(output)?;
                let into = self.scratch.join(format!("is{}", self.asked));
                let (is_done, said) = self.compile(output, &sources, &into, true, &flags)?;
                if !is_done {
                    return Ok(Err(said));
                }
                let mut made: BTreeMap<String, BTreeSet<String>> = todo
                    .iter()
                    .map(|path| (path.clone(), BTreeSet::new()))
                    .collect();
                let failed = |e: std::io::Error| format!("what was compiled cannot be read: {e}");
                for name in files_below(&into).map_err(failed)? {
                    let bytes = std::fs::read(into.join(&name)).map_err(failed)?;
                    let class = ClassFile::read(&bytes).ok_or("a class file that is not known")?;
                    let tail = tail_of(&class);
                    let of = made
                        .iter_mut()
                        .find(|(path, _)| format!("/{path}").ends_with(&format!("/{tail}")));
                    let (path, of) =
                        of.ok_or_else(|| format!("{name} is of no source that was compiled"))?;
                    of.insert(name.clone());
                    let was = known.remove(&name).or_else(|| {
                        let bytes = std::fs::read(classes.join(&name)).ok()?;
                        ClassFile::read(&bytes)
                    });
                    known.insert(name.clone(), class.clone());
                    differences.insert(name.clone(), (path.clone(), was, Some(class)));
                    let to = new.join(&name);
                    std::fs::create_dir_all(to.parent().unwrap_or(&new)).map_err(failed)?;
                    std::fs::rename(into.join(&name), to).map_err(failed)?;
                }
                // What these sources had before and have no more.
                let old = &self.kept.outputs[output].sources;
                let done = &self.work[output].done;
                for (path, is) in &made {
                    let was = done
                        .get(path)
                        .or(old.get(path).map(|source| &source.classes));
                    for name in was.into_iter().flatten().filter(|name| !is.contains(*name)) {
                        let bytes =
                            std::fs::read(new.join(name)).or(std::fs::read(classes.join(name)));
                        let was = bytes.ok().and_then(|bytes| ClassFile::read(&bytes));
                        let _ = std::fs::remove_file(new.join(name));
                        differences.insert(name.clone(), (path.clone(), was, None));
                        hidden.insert(name.clone());
                    }
                }
                hidden.retain(|name| !made.values().any(|is| is.contains(name)));
                if let Some(work) = self.work.get_mut(output) {
                    work.done.extend(made);
                }
            }

            let mut next: BTreeSet<Place> = BTreeSet::new();
            for (name, (path, was, is)) in std::mem::take(&mut differences) {
                let Some(difference) = Difference::between(was.as_ref(), is.as_ref()) else {
                    continue;
                };
                let uses = self.uses()?;
                if let Some(is) = &is {
                    uses.add(&(output.to_string(), path), "", &[is]);
                }
                next.extend(uses.of(name.strip_suffix(".class").unwrap_or(&name), difference));
            }
            // These were compiled together, and saw each other as they are now.
            let here = std::mem::take(&mut todo);
            for (at, path) in next {
                if path == OF_A_TOOL {
                    return Err(format!(
                        "a declaration changed that is used in {at} by what a tool made, such as {}",
                        self.kept.outputs[&at].made.as_deref().unwrap_or("a class")
                    ));
                }
                let sources = self.kept.outputs.get(&at).map(|of| &of.sources);
                let was_there = sources.is_some_and(|all| all.contains_key(&path));
                let is_there = |work: &&mut Work| {
                    work.changed.contains_key(&path) || was_there && !work.gone.contains(&path)
                };
                let Some(work) = self.work.get_mut(&at).filter(is_there) else {
                    continue;
                };
                if at != output {
                    work.stale.insert(path);
                } else if !here.contains(&path) {
                    todo.insert(path);
                }
            }
            if todo.is_empty() {
                if let Some(work) = self.work.get_mut(output) {
                    work.hidden = hidden;
                }
                return Ok(Ok(()));
            }
        }
        Err(format!(
            "what is in {output} depends on itself in too many ways"
        ))
    }

    fn flags_for(&mut self, output: &str) -> Result<Vec<String>, String> {
        let of = &self.kept.outputs[output];
        // A new file says nothing about how the others are compiled, so one of those is asked.
        let place = |path: &String| (output.to_string(), path.clone());
        let is_known = of
            .sources
            .iter()
            .any(|(path, source)| source.is_proven || self.proven.contains(&place(path)));
        if !is_known {
            let can_say = |(path, source): &(&String, &Source)| {
                !source.classes.is_empty() && !of.stale.contains(*path)
            };
            let all = of.sources.iter().filter(can_say);
            let one =
                all.min_by_key(|(_, source)| source.text.as_ref().map_or(usize::MAX, String::len));
            let one = one.map(|(path, _)| path.clone());
            let one = one.ok_or_else(|| format!("nothing shows how {output} is compiled"))?;
            self.prove(output, &BTreeSet::from([one]))?;
        }
        self.kept.outputs[output]
            .flags
            .clone()
            .ok_or_else(|| format!("{output} had no class"))
    }

    /// Compiles all that is different. What comes back is what the compiler has against it.
    fn compile_all(&mut self) -> Result<BTreeMap<String, String>, String> {
        let is_open = |work: &Work| {
            let is_done = |path: &&String| !work.done.contains_key(*path);
            !work.gone.is_empty() && work.done.is_empty() && work.hidden.is_empty()
                || work
                    .changed
                    .keys()
                    .chain(&work.stale)
                    .any(|path| is_done(&path))
        };
        // Whoever is further back on a class path is used by those in front of it.
        let depth = |output: &String| {
            let paths = self.kept.runs();
            let paths = paths.map(|module| &module.path);
            let at = paths.filter_map(|path| {
                let is_it = |entry: &Entry| matches!(entry, Entry::Output(one) if one == output);
                path.iter().position(is_it)
            });
            at.max().unwrap_or(0)
        };
        let mut order: Vec<String> = self.work.keys().cloned().collect();
        order.sort_by_key(|output| std::cmp::Reverse(depth(output)));
        let mut queue: VecDeque<String> = order.into();
        let mut wrong: BTreeMap<String, String> = BTreeMap::new();
        let mut since = 0;
        // The order is a guess, so one that does not compile gets another turn after the others.
        while since < queue.len()
            && let Some(output) = queue.pop_front()
        {
            queue.push_back(output.clone());
            if !is_open(&self.work[&output]) {
                since += 1;
                continue;
            }
            match self.compile_one(&output)? {
                Ok(()) => {
                    wrong.remove(&output);
                    since = 0;
                }
                Err(said) => {
                    wrong.insert(output.clone(), said);
                    since += 1;
                    self.hide(false)?;
                    let _ = std::fs::remove_dir_all(self.new_classes(&output));
                    if let Some(work) = self.work.get_mut(&output) {
                        work.done.clear();
                        work.hidden.clear();
                    }
                }
            }
        }
        Ok(wrong)
    }

    /// Puts the new classes to those that were kept.
    fn keep(&mut self, wrong: &BTreeMap<String, String>) -> Result<BTreeSet<String>, String> {
        let failed = |e: std::io::Error| format!("the classes cannot be kept: {e}");
        self.store.is_changing().map_err(failed)?;
        let mut compiled = BTreeSet::new();
        for (output, path) in &self.proven {
            let of = self.kept.outputs.get_mut(output);
            if let Some(source) = of.and_then(|of| of.sources.get_mut(path)) {
                source.is_proven = true;
            }
        }
        for (output, work) in &self.work {
            let Some(of) = self.kept.outputs.get_mut(output) else {
                continue;
            };
            if wrong.contains_key(output) {
                of.stale = work.stale.clone();
                continue;
            }
            let classes = self.store.classes(output);
            for name in &work.hidden {
                std::fs::remove_file(classes.join(name)).map_err(failed)?;
            }
            let new = self
                .scratch
                .join("new")
                .join(&digest(output.as_bytes())[..16]);
            if new.is_dir() {
                for name in files_below(&new).map_err(failed)? {
                    let to = classes.join(&name);
                    std::fs::create_dir_all(to.parent().unwrap_or(&classes)).map_err(failed)?;
                    std::fs::copy(new.join(&name), to).map_err(failed)?;
                }
            }
            for (path, classes) in &work.done {
                let was = of.sources.remove(path);
                let text = work
                    .changed
                    .get(path)
                    .cloned()
                    .or(was.and_then(|was| was.text));
                let classes = classes.clone();
                of.sources.insert(
                    path.clone(),
                    Source {
                        text,
                        classes,
                        is_proven: true,
                    },
                );
                compiled.insert(path.clone());
            }
            of.sources.retain(|path, _| !work.gone.contains(path));
            of.stale.clear();
        }
        self.store.save(self.kept).map_err(failed)?;
        Ok(compiled)
    }
}
