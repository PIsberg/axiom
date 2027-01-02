//! The project's own build, watched, and what is kept of it for the next time.

use crate::at_once::not_run_for;
use crate::class_file::{ClassFile, Difference};
use crate::kept::{Entry, Jvm, Kept, Module, Output, Runs, Source, Stamp, Store, files_below};
use crate::reports::{Case, Reports, shell};
use crate::tree::{Tree, is_source};
use crate::uses::Uses;
use crate::{Answer, By, Project, Wanted, tools};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

/// How a JVM said that it was started, with the jars that JUnit came from.
#[derive(Default)]
struct Seen {
    jvm: Jvm,
    path: Vec<String>,
    jars: Vec<String>,
    /// Whether it came to its end, and was not ended by a test or from outside.
    has_ended: bool,
    /// Why this cannot be kept.
    not: Option<String>,
    /// Which of those side by side this was, and whether it was for one class, where Surefire
    /// says so.
    fork: Option<(usize, bool)>,
}

pub(crate) fn unescaped(text: &str) -> String {
    let mut found = String::new();
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        match c {
            '\\' => match rest.next() {
                Some('n') => found.push('\n'),
                Some('r') => found.push('\r'),
                Some('t') => found.push('\t'),
                Some(c) => found.push(c),
                None => {}
            },
            c => found.push(c),
        }
    }
    found
}

/// Hands over the keys in a text of `java.util.Properties`. One that is written with a `\` is
/// handed over as a secret, since what it says is not worked out here.
fn keys_in(text: &str, mut each: impl FnMut(&str)) {
    let mut goes_on = false;
    for line in text.replace("\r\n", "\n").split(['\n', '\r']) {
        let slashes = line.len() - line.trim_end_matches('\\').len();
        let was_going_on = goes_on;
        let line = line.trim_start();
        let is_comment = !was_going_on && line.starts_with(['#', '!']);
        goes_on = !is_comment && slashes % 2 == 1;
        if was_going_on || is_comment || line.is_empty() {
            continue;
        }
        let is_end = |c: char| c.is_whitespace() || matches!(c, '=' | ':');
        let key = line.split(is_end).next().unwrap_or("");
        each(if key.contains('\\') { "secret" } else { key });
    }
}

/// The path of something below the root, by what it really is.
fn from_root(root: &Path, path: &Path) -> Option<String> {
    let real = std::fs::canonicalize(path).ok()?;
    let below = real
        .strip_prefix(std::fs::canonicalize(root).ok()?)
        .ok()?
        .to_path_buf();
    Some(below.to_string_lossy().replace('\\', "/"))
}

/// What the name of a secret has in it, without the `.`, `-` and `_` between its words.
const SECRETS: [&str; 11] = [
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "PASSPHRASE",
    "TOKEN",
    "APIKEY",
    "ACCESSKEY",
    "PRIVATEKEY",
    "SIGNINGKEY",
    "CREDENTIAL",
    "AUTHORIZATION",
];

/// Whether a value may be a secret by its name. Where that is wrong, `max.tokens` for one, the
/// build runs each time. The other mistake writes a secret into a file.
fn is_secret(name: &str) -> bool {
    let letters = name.chars().filter(char::is_ascii_alphanumeric);
    let letters = letters.collect::<String>().to_ascii_uppercase();
    SECRETS.iter().any(|word| letters.contains(word))
        || letters.ends_with("PWD")
        || letters.ends_with("PASS")
        || axiom_vmm::native::is_refused_secret(name)
}

/// Whether a text has `key=value` with the name of a secret, as an address of a database can, or
/// somebody in front of the `@` of an address: with a password, or as a token that is the user.
fn has_secret(text: &str) -> bool {
    let is_between = |c: char| c.is_whitespace() || matches!(c, '?' | '&' | ';' | ',' | '"' | '\'');
    let mut pieces = text.split(is_between);
    let has_key = pieces.any(|piece| {
        let mut keys: Vec<&str> = piece.split('=').collect();
        keys.pop();
        let last = |key: &&str| {
            key.rsplit(['/', '\\', ':'])
                .next()
                .unwrap_or("")
                .to_string()
        };
        keys.iter().map(last).any(|key| is_secret(&key))
    });
    let has_user = |address: &str| {
        let host = address.split(|c| is_between(c) || matches!(c, '/' | '#'));
        let who = host.take(1).filter_map(|host| host.rsplit_once('@'));
        who.into_iter().any(|(who, _)| !who.is_empty())
    };
    // `thin:user/password@host`, and `thin:@host` without one.
    let has_user_of_oracle = |address: &str| {
        let who = address.split_once('@').map(|(who, _)| who);
        who.is_some_and(|who| !who.ends_with(':'))
    };
    has_key
        || text.split("://").skip(1).any(has_user)
        || text.split("jdbc:oracle:").skip(1).any(has_user_of_oracle)
}

impl Seen {
    /// Without a secret the tests are others, and it is not written down.
    fn may_be_a_secret(&mut self, name: &str, value: &str) {
        if is_secret(name) || has_secret(value) {
            self.not = Some(format!(
                "the tests are given {name}, which may be a secret and is not kept"
            ));
        }
    }

    fn read(text: &str) -> Option<Self> {
        let mut seen = Self::default();
        let given = {
            let mut command = Command::new("java");
            axiom_vmm::native::confine_environment(&mut command);
            let all = command.get_envs().filter_map(|(name, value)| {
                let name = name.to_string_lossy().to_uppercase();
                Some((name, value?.to_string_lossy().into_owned()))
            });
            all.collect::<HashMap<String, String>>()
        };
        for line in text.lines() {
            let (what, said) = line.split_once('\t')?;
            let said = unescaped(said);
            let pair = || {
                said.split_once('=')
                    .map(|(a, b)| (a.to_string(), b.to_string()))
            };
            match what {
                "runner" => seen.jvm.runner = said,
                "home" => seen.jvm.home = said,
                "directory" => seen.jvm.directory = said,
                // Ours and the one that counts coverage, which would count what is run here to
                // what the build ran.
                "argument"
                    if said.starts_with("-javaagent:")
                        && (said.contains("axiom-quick-") || said.contains("jacoco")) => {}
                "argument" => {
                    if has_secret(&said) {
                        let name = said.split('=').next().unwrap_or("");
                        seen.may_be_a_secret(name, &said);
                    }
                    seen.jvm.arguments.push(said);
                }
                "path" => {
                    let all = std::env::split_paths(&said);
                    seen.path = all
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect();
                }
                "property" => {
                    let is_kept = |(name, _): &(String, String)| {
                        // The last is what was asked for, and not how it is run.
                        let of_build = ["java.class.path", "test"];
                        !of_build.contains(&name.as_str()) && !name.starts_with("surefire.")
                    };
                    let pair = pair().filter(is_kept);
                    if let Some((name, value)) = &pair {
                        seen.may_be_a_secret(name, value);
                    }
                    seen.jvm.properties.extend(pair);
                }
                "environment" => {
                    let is_kept = |(name, value): &(String, String)| {
                        let name = name.to_uppercase();
                        // The second is the command that Maven was started with.
                        let of_build = ["JAVA_TOOL_OPTIONS", "MAVEN_CMD_LINE_ARGS"];
                        !of_build.contains(&name.as_str()) && given.get(&name) != Some(value)
                    };
                    let pair = pair().filter(is_kept);
                    if let Some((name, value)) = &pair {
                        // Where a shell is and was.
                        let is_place = name == "PWD" || name == "OLDPWD";
                        seen.may_be_a_secret(if is_place { "" } else { name }, value);
                    }
                    seen.jvm.environment.extend(pair);
                }
                "setting" => {
                    let pair = pair();
                    if let Some((name, text)) = &pair
                        && name == "configurationParameters"
                    {
                        keys_in(text, |key| seen.may_be_a_secret(key, ""));
                        seen.may_be_a_secret("parameters of JUnit", text);
                    }
                    seen.jvm.settings.extend(pair);
                }
                "unknown" => {
                    seen.not = Some("what Surefire told JUnit was not found".to_string());
                }
                "jar" => seen.jars.push(said),
                "end" => seen.has_ended = true,
                _ => {}
            }
        }
        let is_for_one = seen.jvm.settings.remove("forkTestSet").is_some();
        let fork = seen.jvm.settings.remove("forkNumber");
        let fork = fork.and_then(|number| number.parse().ok());
        seen.fork = fork.map(|number| (number, is_for_one));
        if seen.jvm.runner == "junit4" && !seen.jvm.settings.is_empty() {
            seen.not = Some("JUnit 4 is told by its categories what to run".to_string());
        }
        seen.jvm.properties.sort();
        seen.jvm.environment.sort();
        (!seen.jvm.runner.is_empty()).then_some(seen)
    }
}

/// The JVMs that ran the tests of a module in the same way.
struct Run {
    module: Module,
    started: usize,
    /// Whether each had one class, where Surefire says so.
    is_apart: Option<bool>,
    /// Whether one is told something else than the next, such as a directory with its number in
    /// it. Two cannot be given the same then.
    is_numbered: bool,
}

/// A directory of classes as it was read.
struct Found {
    classes: BTreeMap<String, (Vec<u8>, ClassFile)>,
    others: BTreeMap<String, Vec<u8>>,
}

impl Found {
    fn read(dir: &Path) -> Result<Self, String> {
        let wrong = |e: std::io::Error| format!("{} cannot be read: {e}", dir.display());
        let names = files_below(dir).map_err(wrong)?;
        let read = |name: &String| -> Result<(String, Vec<u8>), String> {
            let bytes = std::fs::read(dir.join(name)).map_err(wrong)?;
            Ok((name.clone(), bytes))
        };
        let read: Result<Vec<(String, Vec<u8>)>, String> = names.par_iter().map(read).collect();
        let (classes, others): (Vec<_>, Vec<_>) = read?
            .into_iter()
            .partition(|(name, _)| name.ends_with(".class"));
        let parse = |(name, bytes): (String, Vec<u8>)| {
            let class = ClassFile::read(&bytes)
                .ok_or_else(|| format!("{name} is a class file that is not known here"))?;
            Ok((name, (bytes, class)))
        };
        let classes: Result<BTreeMap<_, _>, String> = classes.into_par_iter().map(parse).collect();
        Ok(Self {
            classes: classes?,
            others: others.into_iter().collect(),
        })
    }
}

/// The file that a class says it was compiled from, as the end of a path.
pub(crate) fn tail_of(class: &ClassFile) -> String {
    let (package, name) = class.name.rsplit_once('/').unwrap_or(("", &class.name));
    let outer = format!("{}.java", name.split('$').next().unwrap_or(name));
    let source = class.source.as_ref().unwrap_or(&outer);
    match package {
        "" => source.clone(),
        package => format!("{package}/{source}"),
    }
}

/// What is in front of an end of a path, with the slash, when it ends like that.
fn before<'a>(path: &'a str, tail: &str) -> Option<&'a str> {
    let before = path.strip_suffix(tail)?;
    (before.is_empty() || before.ends_with('/')).then_some(before)
}

/// What is said where a JVM is too old for an agent, by the JVM, and by Surefire about one that
/// ended.
const CANNOT_LOAD: [&str; 3] = [
    "UnsupportedClassVersionError",
    "processing of -javaagent failed",
    "The forked VM terminated without",
];

/// Runs a command of the project and keeps what it built, if that can be told.
pub(crate) fn build(project: &Project, command: &str, wanted: &[Wanted]) -> Result<Answer, String> {
    let started = Instant::now();
    let failed = |e: std::io::Error| format!("nothing can be kept of a build: {e}");
    let store = Store::open(project.root, project.build).map_err(failed)?;
    let scratch = tempfile::tempdir().map_err(failed)?;
    let tree = Tree::of(project.root, project.files);
    let sources = tree.sources();
    let build_files = tree.build_files();
    let directory = project.root.join(project.build);
    let reports = Reports::below(&directory);

    let run = |agent: Option<String>| {
        let options = agent.map(|agent| match std::env::var("JAVA_TOOL_OPTIONS") {
            Ok(theirs) if !theirs.trim().is_empty() => format!("{theirs} {agent}"),
            _ => agent,
        });
        let options = options.map(|options| ("JAVA_TOOL_OPTIONS".to_string(), options));
        let mut run = shell(command);
        run.current_dir(project.root);
        axiom_vmm::native::run_with(run, options.as_slice(), project.timeout)
            .map_err(|e| format!("could not run `{command}`: {e}"))
    };
    let jar = tools::jar(project.root);
    let agent = |jar: &PathBuf| {
        format!(
            "\"-javaagent:{}={}\"",
            jar.display(),
            scratch.path().display()
        )
    };
    let mut unseen = jar.as_ref().err().cloned();
    let mut done = run(jar.as_ref().ok().map(agent))?;
    // Java 8 cannot load what rides along, and then no test of theirs runs. That is not their fault.
    let said = format!("{}{}", done.stdout, done.stderr);
    if unseen.is_none()
        && !done.succeeded()
        && !done.timed_out
        && CANNOT_LOAD.iter().any(|mark| said.contains(mark))
        && reports.since(&directory).is_empty()
    {
        unseen = Some("a JVM of the build cannot be watched, which takes Java 11".to_string());
        done = run(None)?;
    }
    if done.timed_out {
        return Err(format!(
            "`{command}` was ended after {} s; raise AXIOM_TEST_TIMEOUT_SECS if it takes longer",
            project.timeout.as_secs()
        ));
    }
    let mut answer = Answer::of(By::Build);
    answer.add(reports.since(&directory));
    answer.succeeded = done.succeeded();
    answer.output = format!("{}{}", done.stdout, done.stderr);
    answer.seconds = started.elapsed().as_secs_f64();

    let mut seen = Vec::new();
    for entry in std::fs::read_dir(scratch.path()).map_err(failed)? {
        let text = std::fs::read_to_string(entry.map_err(failed)?.path()).unwrap_or_default();
        seen.extend(Seen::read(&text));
    }
    let is_same = tree.sources() == sources && tree.build_files() == build_files;
    answer.not_kept = if unseen.is_some() {
        unseen
    } else if !is_same {
        Some("the source changed while it was built".to_string())
    } else {
        let root = project.root.to_string_lossy().into_owned();
        let old = store
            .load(&root)
            .filter(|old| old.build_files == build_files);
        let is_known = old.is_some();
        let mut kept = old.unwrap_or_default();
        kept.build_files = build_files;
        // What was to come after a test that ended its JVM was not passed over.
        let is_all = answer.succeeded && seen.iter().all(|jvm| jvm.has_ended);
        for one in wanted {
            if answer.ran.contains_key(&one.class) {
                kept.not_run.remove(&one.file);
            } else if is_all && one.methods.is_none() {
                let what_for = not_run_for(project, &one.file);
                kept.not_run.insert(one.file.clone(), what_for);
            }
        }
        if !seen.is_empty() {
            keep(project, &store, &tree, seen, kept, &answer).err()
        } else if is_known {
            store.save(&mut kept).map_err(failed).err()
        } else {
            Some("no JVM was seen that ran tests with JUnit".to_string())
        }
    };
    Ok(answer)
}

fn keep(
    project: &Project,
    store: &Store,
    tree: &Tree,
    seen: Vec<Seen>,
    mut kept: Kept,
    built: &Answer,
) -> Result<(), String> {
    let (seconds, ran) = (built.seconds, &built.ran);
    (kept.root, kept.seconds) = (project.root.to_string_lossy().into_owned(), seconds);

    // By the directory of the tests and by what one run of them differs from another in.
    let mut modules: BTreeMap<String, BTreeMap<String, Run>> = BTreeMap::new();
    let mut outputs: BTreeSet<String> = BTreeSet::new();
    for seen in seen {
        if let Some(why) = seen.not {
            return Err(why);
        }
        let entries = |all: &[String], known: &[Entry]| -> Result<Vec<Entry>, String> {
            let mut path: Vec<Entry> = Vec::new();
            for entry in all {
                let at = Path::new(entry);
                let one = if at.is_dir() {
                    let inside = from_root(project.root, at);
                    Entry::Output(inside.ok_or_else(|| {
                        format!("{entry} is on the class path and not in the project")
                    })?)
                } else if let Some(stamp) = Stamp::of(at) {
                    Entry::Jar(entry.clone(), stamp)
                } else {
                    continue;
                };
                if !known.contains(&one) && !path.contains(&one) {
                    path.push(one);
                }
            }
            Ok(path)
        };
        let path = entries(&seen.path, &[])?;
        // Maven itself has JUnit too, and no classes of the project. The tests come first.
        let Some(Entry::Output(tests)) = path.first().cloned() else {
            continue;
        };
        let behind = entries(&seen.jars, &path)?;
        outputs.extend(path.iter().chain(&behind).filter_map(|entry| match entry {
            Entry::Output(one) => Some(one.clone()),
            Entry::Jar(..) => None,
        }));
        // A number can be that of the JVM, which the command for it may have in it.
        let of_run = format!(
            "{:?}{:?}{:?}{:?}",
            seen.jvm.settings, seen.jvm.arguments, seen.jvm.properties, seen.jvm.runner
        );
        let of_run = of_run.replace(|c: char| c.is_ascii_digit(), "");
        let module = Module {
            jvm: seen.jvm,
            path,
            behind,
            is_apart: true,
            forks: 1,
        };
        let runs = modules.entry(tests).or_default();
        let run = runs.entry(of_run).or_insert_with(|| Run {
            module: module.clone(),
            started: 0,
            is_apart: None,
            is_numbered: false,
        });
        run.started += 1;
        if let Some((number, is_for_one)) = seen.fork {
            run.module.forks = run.module.forks.max(number);
            run.is_apart = Some(is_for_one);
        }
        run.is_numbered |= run.module.jvm != module.jvm;
    }
    if outputs.is_empty() {
        return Err("no directory of classes was on the class path of the tests".to_string());
    }

    let names = tree.by_name();
    let mut made: BTreeMap<String, (Output, Found)> = BTreeMap::new();
    for at in &outputs {
        let found = Found::read(&project.root.join(at))?;
        let inside = format!("{at}/");
        let module = tree
            .module_of(&inside)
            .ok_or_else(|| format!("no pom.xml is above {at}"))?;
        let output = output_of(tree, module, &names, &found, project.root)?;
        made.insert(at.clone(), (output, found));
    }
    let all: Vec<&BTreeSet<String>> = made.values().map(|(output, _)| &output.roots).collect();
    for (n, roots) in all.iter().enumerate() {
        if let Some(root) = all[..n]
            .iter()
            .find_map(|other| roots.intersection(other).next())
        {
            return Err(format!("{root} is compiled into several directories"));
        }
    }

    // Who was kept before and is not a part of this build was compiled with what was there then.
    let others: Vec<String> = kept
        .outputs
        .keys()
        .filter(|at| !made.contains_key(*at))
        .cloned()
        .collect();
    if !others.is_empty() {
        let mut uses = Uses::default();
        for at in &others {
            let found = Found::read(&store.classes(at))?;
            for (path, source) in &kept.outputs[at].sources {
                let classes = source
                    .classes
                    .iter()
                    .filter_map(|name| found.classes.get(name));
                let classes: Vec<&ClassFile> = classes.map(|(_, class)| class).collect();
                let text = source.text.as_deref().unwrap_or("");
                uses.add(&(at.clone(), path.clone()), text, &classes);
            }
        }
        for (at, (_, is)) in &made {
            if !kept.outputs.contains_key(at) {
                continue;
            }
            let was = Found::read(&store.classes(at))?;
            let all: BTreeSet<&String> = was.classes.keys().chain(is.classes.keys()).collect();
            for name in all {
                let [was, is] = [&was, is].map(|all| all.classes.get(name).map(|(_, class)| class));
                let Some(difference) = Difference::between(was, is) else {
                    continue;
                };
                let name = name.strip_suffix(".class").unwrap_or(name);
                for (at, source) in uses.of(name, difference) {
                    if let Some(output) = kept.outputs.get_mut(&at) {
                        output.stale.insert(source);
                    }
                }
            }
        }
    }

    let failed = |e: std::io::Error| format!("the classes cannot be kept: {e}");
    store.is_changing().map_err(failed)?;
    for (at, (output, found)) in made {
        let to = store.classes(&at);
        let classes = found.classes.iter().map(|(name, (bytes, _))| (name, bytes));
        let all: BTreeMap<&String, &Vec<u8>> = classes.chain(&found.others).collect();
        copy(&all, &to).map_err(failed)?;
        kept.outputs.insert(at, output);
    }
    for (tests, runs) in modules {
        let has = |class: &&String| {
            let file = format!("{}.class", class.replace('.', "/"));
            let mut sources = kept.outputs[&tests].sources.values();
            sources.any(|source| source.classes.contains(&file))
        };
        let classes = ran.keys().filter(has).count();
        let was = kept.modules.remove(&tests);
        let old = || was.iter().flat_map(|runs| runs.all.values());
        let was_apart = old().next().is_none() || old().any(|run| run.is_apart);
        let forks = old().map(|run| run.forks).max();
        let run = |run: Run| {
            let mut module = run.module;
            module.is_apart = run.is_apart.unwrap_or(match (run.started, classes) {
                (1, 2..) => false,
                // With one class nothing shows whether the next would have got another JVM.
                (1, _) => was_apart,
                _ => true,
            });
            // A build of a few classes has fewer side by side than there can be.
            module.forks = match run.is_numbered {
                true => 1,
                false => module.forks.max(forks.unwrap_or(1)),
            };
            module
        };
        let mut all: BTreeMap<String, Module> = runs
            .into_iter()
            .map(|(name, one)| (name, run(one)))
            .collect();
        let is_red = |case: &Case| {
            let class = case.class.split('$').next().unwrap_or_default();
            has(&&class.to_string())
        };
        let is_cut = !built.succeeded && built.failed.iter().any(is_red);
        let was = was.unwrap_or(Runs {
            is_cut: true,
            ..Runs::default()
        });
        let (mut asked, mut for_nobody) = (was.asked, was.for_nobody);
        if !is_cut {
            let is_settled = |test: &String| {
                let class = test.split_once("class:").map_or("", |(_, rest)| rest);
                ran.contains_key(class.split(']').next().unwrap_or(""))
            };
            for_nobody.extend(asked.iter().filter(|test| is_settled(test)).cloned());
            asked.retain(|test| !is_settled(test));
        }
        let said = tree.runs_of(&kept.outputs[&tests].module, &built.output);
        // One that ended early has not said how many there are.
        let is_all = !is_cut && said > 0 && all.len() >= said;
        let seen: BTreeSet<BTreeMap<String, String>> =
            all.values().map(|run| run.jvm.settings.clone()).collect();
        let is_gone = |old: &Module| is_all || seen.contains(&old.jvm.settings);
        for (name, old) in was.all.into_iter().filter(|(_, old)| !is_gone(old)) {
            // Not seen this time, which says nothing.
            let is_there = |entry: &Entry| match entry {
                Entry::Jar(jar, stamp) => Stamp::of(Path::new(jar)).as_ref() == Some(stamp),
                Entry::Output(_) => true,
            };
            if old.path.iter().chain(&old.behind).all(is_there) {
                all.entry(name).or_insert(old);
            }
        }
        let runs = Runs {
            is_whole: is_all || is_cut && was.is_whole,
            is_cut: is_cut && was.is_cut,
            all,
            asked,
            for_nobody,
        };
        kept.modules.insert(tests, runs);
    }
    kept.data = tree.data_of(&kept);
    kept.refuses = tree.refusals(&kept);
    store.save(&mut kept).map_err(failed)
}

/// Makes a directory have these files and no other. Most of them are there from the last time.
fn copy(all: &BTreeMap<&String, &Vec<u8>>, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for name in files_below(to)? {
        if !all.contains_key(&name) {
            std::fs::remove_file(to.join(name))?;
        }
    }
    let directories: BTreeSet<&str> = all
        .keys()
        .filter_map(|name| name.rsplit_once('/').map(|(directory, _)| directory))
        .collect();
    for directory in directories {
        std::fs::create_dir_all(to.join(directory))?;
    }
    all.par_iter().try_for_each(|(name, bytes)| {
        let path = to.join(name);
        match std::fs::read(&path) {
            Ok(there) if there == **bytes => Ok(()),
            _ => std::fs::write(&path, bytes),
        }
    })
}

/// Which source each of the classes is from, and what else is there.
fn output_of(
    tree: &Tree,
    module: &str,
    names: &HashMap<&str, Vec<&str>>,
    found: &Found,
    root: &Path,
) -> Result<Output, String> {
    let mut output = Output {
        module: module.to_string(),
        ..Output::default()
    };
    let mut undecided: Vec<(&String, String, Vec<&str>)> = Vec::new();
    let mut of_source: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let (mut majors, mut has) = (BTreeSet::new(), BTreeSet::new());
    let mut is_preview = false;
    for (name, (_, class)) in &found.classes {
        if format!("{}.class", class.name) != *name {
            return Err(format!(
                "{name} is not where a class of its name is looked for"
            ));
        }
        majors.insert(class.major);
        is_preview |= class.is_preview;
        has.extend(class.has.iter().copied());
        if class.source.is_some() {
            has.insert("source");
        }
        let tail = tail_of(class);
        let file = tail.rsplit('/').next().unwrap_or(&tail);
        let here = names.get(file).into_iter().flatten().copied();
        let here: Vec<&str> = here
            .filter(|path| tree.module_of(path) == Some(module))
            .collect();
        let exact: Vec<&str> = here
            .iter()
            .copied()
            .filter(|path| before(path, &tail).is_some())
            .collect();
        // Only in Java is the package always the directory.
        let all = if exact.is_empty() && !file.ends_with(".java") {
            here
        } else {
            exact
        };
        match all[..] {
            [] => {
                output.made.get_or_insert(class.name.clone());
            }
            [one] => {
                output.roots.extend(before(one, &tail).map(str::to_string));
                of_source.entry(one).or_default().insert(name.clone());
            }
            _ => undecided.push((name, tail, all)),
        }
    }
    for (name, tail, all) in undecided {
        let is_root =
            |path: &&str| before(path, &tail).is_some_and(|root| output.roots.contains(root));
        let all: Vec<&str> = all.into_iter().filter(is_root).collect();
        match all[..] {
            [one] => drop(of_source.entry(one).or_default().insert(name.clone())),
            _ => drop(output.made.get_or_insert(name.clone())),
        }
    }
    let [major] = majors.iter().copied().collect::<Vec<u16>>()[..] else {
        if majors.is_empty() {
            return Ok(output);
        }
        return Err("there are classes for several versions of Java".to_string());
    };
    let mut flags = vec!["--release".to_string(), (major - 44).to_string()];
    flags.push(
        match (
            has.contains("vars"),
            has.contains("lines"),
            has.contains("source"),
        ) {
            (true, ..) => "-g".to_string(),
            (_, true, _) => "-g:source,lines".to_string(),
            (.., true) => "-g:source".to_string(),
            _ => "-g:none".to_string(),
        },
    );
    if has.contains("parameters") {
        flags.push("-parameters".to_string());
    }
    if is_preview {
        flags.push("--enable-preview".to_string());
    }
    output.flags = Some(flags);

    let below = output
        .roots
        .iter()
        .flat_map(|root| tree.below(root, module));
    let mut all: BTreeSet<&str> = below
        .map(String::as_str)
        .filter(|path| is_source(path))
        .collect();
    all.extend(of_source.keys());
    for path in all {
        let bytes =
            std::fs::read(root.join(path)).map_err(|e| format!("{path} cannot be read: {e}"))?;
        let source = Source {
            text: String::from_utf8(bytes).ok(),
            classes: of_source.remove(path).unwrap_or_default(),
            is_proven: false,
        };
        output.sources.insert(path.to_string(), source);
    }

    for (name, bytes) in &found.others {
        let file = name.rsplit('/').next().unwrap_or(name);
        let here = names.get(file).into_iter().flatten().copied();
        let named: Vec<&str> = here.filter(|path| before(path, name).is_some()).collect();
        let is_same =
            |path: &&&str| std::fs::read(root.join(path)).is_ok_and(|there| there == *bytes);
        let of_module = named
            .iter()
            .filter(|path| tree.module_of(path) == Some(module));
        let from = of_module.chain(&named).find(is_same);
        if named.is_empty() && name.starts_with("META-INF/services/") {
            output.made.get_or_insert(name.clone());
        }
        output
            .copies
            .insert(name.clone(), from.map(|path| path.to_string()));
    }
    let copied: BTreeSet<&str> = output
        .copies
        .values()
        .flatten()
        .map(String::as_str)
        .collect();
    let roots = output
        .copies
        .iter()
        .filter_map(|(name, from)| before(from.as_ref()?, name));
    let is_plain = |root: &&str| {
        let of = tree.module_of(root).unwrap_or("");
        !root.is_empty()
            && tree
                .below(root, of)
                .all(|path| copied.contains(path.as_str()))
    };
    let plain: BTreeSet<String> = roots.filter(is_plain).map(str::to_string).collect();
    output.copied_from = plain;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(lines: &[&str]) -> Seen {
        let lines = ["runner\tplatform"].iter().chain(lines).copied();
        let text: Vec<&str> = lines.collect();
        Seen::read(&text.join("\n")).expect("a JVM of tests")
    }

    #[test]
    fn a_secret_is_not_kept_wherever_it_is() {
        for line in [
            "argument\t-Ddb.password=x",
            "property\tdb.password=x",
            "environment\tDB_PASSWORD=x",
            "setting\tconfigurationParameters=a = b\\ndb.password = x",
            "setting\tconfigurationParameters=a = b\\\\\\nc\\n  db.password:x",
            "setting\tconfigurationParameters=db.pass\\\\u0077ord x",
            "argument\t-Ddb.passwd=x",
            "argument\t-javaagent:/lib/agent.jar=token=x",
            "argument\t-Djdbc=jdbc:postgresql://h/shop?user=a&password=x",
            "property\tapi.token=x",
            "property\tserviceApiKey=x",
            "property\tdb.pwd=x",
            "property\tpwd=x",
            "property\tdb.pass=x",
            "property\tjdbc=jdbc:sqlserver://h;user=a;pwd=x",
            "property\tjdbc=jdbc:oracle:thin:a/x@h:1521/shop",
            "property\trepository=https://x@h/repository",
            "environment\tDB_PASS=x",
            "property\trepository=https://a:x@h/repository",
            "environment\tSSH_PASSPHRASE=x",
            "environment\tDATABASE_URL=postgres://a:x@h/shop",
            "setting\tconfigurationParameters=shop.url = https://a:x@h/",
        ] {
            assert!(seen(&[line]).not.is_some(), "{line}");
        }
        for line in [
            "argument\t-Dshop.word=a",
            "property\tshop.word=a",
            "environment\tWORD=a",
            "environment\tPWD=/shop",
            "environment\tOLDPWD=/shop",
            "property\tjdbc=jdbc:oracle:thin:@h:1521/shop",
            "property\tmail=a@b",
            "argument\t-Dshop.at=https://h:80/a@b",
            "argument\t-javaagent:/lib/token/agent.jar=word=a",
            "argument\t--add-opens=java.base/java.lang=ALL-UNNAMED",
            "property\tauthor=a",
            "setting\tconfigurationParameters=# a password\\nshop.word = password",
        ] {
            assert_eq!(seen(&[line]).not, None, "{line}");
        }
    }

    #[test]
    fn the_reason_does_not_say_the_secret() {
        for line in [
            "argument\t-Ddb.passwd=hush",
            "argument\t-Djdbc=jdbc:postgresql://a:hush@h/shop",
            "property\trepository=https://a:hush@h/repository",
            "setting\tconfigurationParameters=shop.url = https://a:hush@h/",
        ] {
            let why = seen(&[line]).not.expect(line);
            assert!(!why.contains("hush"), "{why}");
        }
        let seen = seen(&["environment\tMAVEN_CMD_LINE_ARGS=test -Ddb.passwd=hush"]);
        assert!(seen.not.is_none() && seen.jvm.environment.is_empty());
    }

    #[test]
    fn what_was_asked_for_is_no_part_of_how_it_runs() {
        let [one, other] = ["ATest", "BTest"].map(|test| {
            let test = format!("property\ttest={test}");
            seen(&[&test, "property\tshop.word=a"]).jvm
        });
        assert_eq!(one, other);
        assert_eq!(one.properties.len(), 1);
    }

    #[test]
    fn who_shares_a_jvm_is_said_by_surefire() {
        let shared = seen(&["setting\tforkNumber=2"]);
        assert_eq!(shared.fork, Some((2, false)));
        let apart = seen(&[
            "setting\tforkNumber=1",
            "setting\tforkTestSet=java.lang.Class|A",
        ]);
        assert_eq!(apart.fork, Some((1, true)));
        assert!(apart.jvm.settings.is_empty());
        assert_eq!(seen(&[]).fork, None);
    }
}
