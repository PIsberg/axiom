//! How the runners of each language are told which tests to run.

pub(crate) mod jvm;

use axiom_ast::AstIndex;
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::rc::Rc;

/// How long a command can be. Windows takes 8,191 characters where a script starts it.
const LONGEST: usize = 6_000;
/// How many tests are worth naming.
const NAMED: usize = 50;

/// The tests of one file: those to run, and how many there are.
struct OfFile<'a> {
    file: &'a str,
    names: Vec<&'a str>,
    total: usize,
}

/// The files that one build runs, and whether it is to run all that it has.
struct Build<'a> {
    files: Vec<OfFile<'a>>,
    is_everything: bool,
}

/// What an agent is told to do about the tests that a change can break.
#[derive(Default)]
pub(crate) struct ToRun {
    pub commands: Vec<String>,
    /// Tests that no runner is known for here.
    pub by_hand: Vec<String>,
    /// Why some of those have no command, though their runner is known.
    pub because: BTreeSet<&'static str>,
}

/// The commands that run `tests`, and the tests that there is none for. A command
/// can run more than it has to and never less. Those of the builds that a changed file is in
/// come first: the others may use what was installed of it, and not what is here.
pub(crate) fn to_run(
    index: &AstIndex,
    root: &Path,
    changed: &[String],
    tests: &BTreeSet<String>,
    every: &BTreeSet<String>,
) -> ToRun {
    let by_file = index.by_file(every);
    let manifests = Manifests::of(index, root);
    manifests.look_ahead(manifests_above(by_file.keys()));
    let mut by_hand = BTreeSet::new();
    let mut because = BTreeSet::new();
    let mut by_language: BTreeMap<&str, BTreeMap<(&str, &str), Build>> = BTreeMap::new();
    for (file, all) in &by_file {
        let total = all.len();
        // What a runner is told: the test, its class, or no more than its file.
        let is_said = |key: &&str| match language_of(file) {
            "jvm" => is_name(index.outer_class(key)),
            "script" => true,
            _ => can_be_said(key),
        };
        let (names, unsaid): (Vec<&str>, Vec<&str>) = all
            .iter()
            .copied()
            .filter(|key| tests.contains(*key))
            .partition(is_said);
        by_hand.extend(unsaid.iter().map(|key| key.to_string()));
        let build = can_be_said(file)
            .then(|| manifests.build_of(file))
            .flatten();
        let Some(build) = build else {
            by_hand.extend(names.iter().map(|key| key.to_string()));
            continue;
        };
        let builds = by_language.entry(language_of(file)).or_default();
        let empty = || Build {
            files: Vec::new(),
            is_everything: false,
        };
        let build = builds.entry(build).or_insert_with(empty);
        build.files.push(OfFile { file, names, total });
    }

    let own = changed.iter().filter_map(|file| manifests.build_of(file));
    let own: BTreeSet<(&str, &str)> = own.collect();
    let mut commands: Vec<(bool, String)> = Vec::new();
    for (language, mut builds) in by_language {
        for build in builds.values_mut() {
            let here: usize = build.files.iter().map(|of| of.names.len()).sum();
            let all: usize = build.files.iter().map(|of| of.total).sum();
            // A long list that is half of them or more takes longer to read than it saves.
            build.is_everything = here == all || (here > NAMED && 2 * here >= all);
            build.files.retain(|of| !of.names.is_empty());
        }
        builds.retain(|_, build| !build.files.is_empty());
        for ((tool, dir), build) in &builds {
            let is_other = !own.contains(&(tool, dir));
            let of_jvm = match *tool {
                "mvn" => jvm::maven(&manifests, dir, build),
                "gradle" => jvm::gradle(&manifests, dir, build),
                _ => jvm::Told::default(),
            };
            by_hand.extend(of_jvm.left.iter().map(|key| key.to_string()));
            because.extend(of_jvm.because);
            let run = match *tool {
                "cargo" => cargo(&manifests, dir, build),
                "pytest" => pytest(build),
                "go" => go(dir, build),
                "mvn" | "gradle" => of_jvm.commands,
                _ => script(&manifests, dir, build),
            };
            commands.extend(run.into_iter().map(|command| (is_other, command)));
        }
        if language == "rs" && !builds.is_empty() {
            for (workspace, command) in documentation(index, &manifests, &builds) {
                let is_other = !own.contains(&("cargo", workspace.as_str()));
                commands.push((is_other, command));
            }
        }
    }
    commands.sort_by_key(|(is_other, _)| *is_other);
    let commands = commands.into_iter().map(|(_, command)| command);
    ToRun {
        commands: commands.collect(),
        by_hand: by_hand.into_iter().collect(),
        because,
    }
}

/// Files with one of these are run by the same runner.
fn language_of(file: &str) -> &str {
    match file.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "java" | "kt" | "scala" => "jvm",
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => "script",
        other => other,
    }
}

/// The manifests that `build_of` can ask for to say who runs these files.
fn manifests_above<'a>(files: impl Iterator<Item = &'a String>) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut done = BTreeSet::new();
    for file in files {
        let language = language_of(file);
        let names: &[&str] = match language {
            "jvm" => &["pom.xml", jvm::BUILDS[0], jvm::BUILDS[1]],
            "rs" => &["Cargo.toml"],
            "go" => &["go.mod"],
            "script" => &["package.json"],
            _ => continue,
        };
        let mut rest = file.as_str();
        while !rest.is_empty() {
            rest = rest.rsplit_once('/').map_or("", |(above, _)| above);
            // What is above this one is there as well.
            if !done.insert((language, rest)) {
                break;
            }
            found.extend(names.iter().map(|name| jvm::joined(rest, name)));
        }
    }
    found
}

/// What says how a directory is built, each file read once.
pub(crate) struct Manifests<'a> {
    index: &'a AstIndex,
    root: &'a Path,
    read: RefCell<HashMap<String, Option<Rc<str>>>>,
    poms: RefCell<HashMap<String, Option<Rc<jvm::Pom>>>>,
}

impl<'a> Manifests<'a> {
    pub(crate) fn of(index: &'a AstIndex, root: &'a Path) -> Self {
        Self {
            index,
            root,
            read: RefCell::default(),
            poms: RefCell::default(),
        }
    }

    /// Reads these at once, whether they are there or not. In a tree with 900 directories of Java
    /// that is 11,000 questions to the disk, and one after the other they take longer than the
    /// graph.
    pub(crate) fn look_ahead(&self, paths: BTreeSet<String>) {
        let index = self.index;
        let read = |path: String| {
            let text = index.manifest(&path);
            (path, text)
        };
        let found: Vec<(String, Option<String>)> = paths.into_par_iter().map(read).collect();
        let found = found.into_iter();
        let found = found.map(|(path, text)| (path, text.map(Rc::from)));
        self.read.borrow_mut().extend(found);
    }

    pub(crate) fn text(&self, dir: &str, name: &str) -> Option<Rc<str>> {
        let path = match dir {
            "" => name.to_string(),
            dir => format!("{dir}/{name}"),
        };
        let mut known = self.read.borrow_mut();
        let read = |path: &String| self.index.manifest(path).map(Rc::from);
        known.entry(path).or_insert_with_key(read).clone()
    }

    /// The directories above a file that have one of these in them, the nearest first. The
    /// root is "".
    pub(crate) fn above<'b>(
        &'b self,
        file: &'b str,
        names: &'b [&'b str],
    ) -> impl Iterator<Item = &'b str> {
        let mut rest = Some(file);
        std::iter::from_fn(move || {
            let dir = rest?.rsplit_once('/').map_or("", |(above, _)| above);
            rest = (!dir.is_empty()).then_some(dir);
            Some(dir)
        })
        .filter(move |dir| names.iter().any(|name| self.text(dir, name).is_some()))
    }

    /// What runs the tests of a file, and the directory that it is started in. That is the one
    /// whose build the file is a part of: Maven that is started further up does not find the
    /// test, and says that all is well.
    pub(crate) fn build_of<'b>(&'b self, file: &'b str) -> Option<(&'static str, &'b str)> {
        match language_of(file) {
            "rs" => {
                let mut dirs = self.above(file, &["Cargo.toml"]).peekable();
                let package = *dirs.peek()?;
                let is_of = |dir: &&str| {
                    let manifest = self.text(dir, "Cargo.toml").unwrap_or_default();
                    let is_one = manifest.lines().any(|line| line.trim() == "[workspace]");
                    is_one && !leaves_out(&manifest, below(dir, package))
                };
                Some(("cargo", dirs.find(is_of).unwrap_or(package)))
            }
            "py" => Some(("pytest", "")),
            "go" => Some(("go", self.above(file, &["go.mod"]).next()?)),
            "jvm" => {
                let (settings, builds) = (&jvm::SETTINGS, &jvm::BUILDS);
                let mut poms = self.above(file, &["pom.xml"]);
                let of_gradle = self.above(file, builds).next();
                // Whichever is nearer, and Maven where a directory has both.
                let of_maven = poms
                    .next()
                    .filter(|dir| of_gradle.is_none_or(|of| dir.len() >= of.len()));
                if let Some(mut build) = of_maven {
                    for dir in poms {
                        let pom = self.text(dir, "pom.xml").unwrap_or_default();
                        if modules(&pom).any(|module| module == below(dir, build)) {
                            build = dir;
                        }
                    }
                    return Some(("mvn", build));
                }
                let of_settings = self.above(file, settings).next();
                let build = of_settings.or_else(|| self.above(file, builds).last())?;
                Some(("gradle", build))
            }
            "script" => {
                let package = self.above(file, &["package.json"]).next();
                Some(("script", package.unwrap_or("")))
            }
            _ => None,
        }
    }
}

/// Whether the manifest of a Rust workspace says that a directory is none of it.
fn leaves_out(manifest: &str, dir: &str) -> bool {
    let without_comments = manifest
        .lines()
        .map(|line| line.split('#').next().unwrap_or(line));
    let text: String = without_comments.collect();
    let Some((_, list)) = text.split_once("exclude") else {
        return false;
    };
    let list = list.trim_start().strip_prefix('=').unwrap_or("");
    let list = list.split(']').next().unwrap_or(list);
    let mut left_out = list.split(['"', '\'']).skip(1).step_by(2);
    left_out.any(|out| {
        let out = out.trim_end_matches('/');
        dir == out
            || dir
                .strip_prefix(out)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// The directories that a pom.xml names as its modules, whatever profile is on. Those of a
/// profile are none of it here, since nobody may have asked for that.
fn modules(pom: &str) -> impl Iterator<Item = String> {
    let pom = without(&without(pom, "<!--", "-->"), "<profiles>", "</profiles>");
    let names = ["module", "subproject"].map(|tag| {
        let open = format!("<{tag}>");
        let parts = pom.split(open.as_str()).skip(1);
        let names = parts.filter_map(|part| part.split('<').next());
        let names = names.map(|name| {
            let name = name.trim().trim_start_matches("./");
            let name = name.strip_suffix("pom.xml").unwrap_or(name);
            name.trim_end_matches('/').to_string()
        });
        names.collect::<Vec<String>>()
    });
    names.into_iter().flatten()
}

/// A text without what is between two marks, those included.
fn without(text: &str, open: &str, close: &str) -> String {
    let mut left = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(open) {
        left.push_str(before);
        rest = after.split_once(close).map_or("", |(_, after)| after);
    }
    left + rest
}

/// A path below a directory.
pub(crate) fn below<'a>(dir: &str, file: &'a str) -> &'a str {
    match file.strip_prefix(dir) {
        Some(rest) => rest.trim_start_matches('/'),
        None => file,
    }
}

/// A letter or a digit that is one to every shell. Windows hands an argument to a program in
/// its code page, and these click letters and modifiers become `|`, `!`, quotes and `^` there.
pub(crate) fn is_letter(c: char) -> bool {
    c.is_alphanumeric() && !matches!(c, '\u{1c0}'..='\u{1c3}' | '\u{2b0}'..='\u{2ff}')
}

/// Whether a path, or a test by its key, can stand in a command. An agent runs what it is
/// given, and a repository can have a file called `$(...)`, which a shell runs between quotes
/// as well. This lists what is harmless there and not what is not: PowerShell takes three
/// more characters for a double quote, which a list of the others had missed. No part starts
/// with a dash, since a runner that is started further down gets the rest as an option.
pub(crate) fn can_be_said(path: &str) -> bool {
    !path.split('/').any(|part| part.starts_with('-'))
        && path
            .chars()
            .all(|c| is_letter(c) || "_-./:=@+, []()".contains(c))
}

/// Whether a class can stand in a command. What runs Java is given it between no quotes.
pub(crate) fn is_name(class: &str) -> bool {
    class.chars().all(|c| is_letter(c) || c == '_')
}

/// A path that can be said, as an argument for a shell.
pub(crate) fn quoted(path: &str) -> String {
    // PowerShell reads `@a` and `a,b` as something else than text.
    let is_plain = |c: char| is_letter(c) || "_-./:=+".contains(c);
    match path.chars().all(is_plain) {
        true => path.to_string(),
        false => format!("\"{path}\""),
    }
}

/// Commands with as many of the arguments each as there is room for. `around` has what is in
/// front of them and what is behind.
fn in_parts(
    around: (&str, &str),
    between: &str,
    arguments: impl Iterator<Item = String>,
) -> Vec<String> {
    let (start, end) = around;
    let mut commands: Vec<String> = Vec::new();
    for argument in arguments {
        match commands.last_mut() {
            Some(last) if last.len() + argument.len() < LONGEST => {
                last.push_str(between);
                last.push_str(&argument);
            }
            _ => commands.push(format!("{start}{argument}")),
        }
    }
    for command in &mut commands {
        command.push_str(end);
    }
    commands
}

/// The name of the package in a manifest.
fn package_name(manifest: &str) -> Option<&str> {
    let mut in_package = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if let Some((key, value)) = line.split_once('=').filter(|_| in_package)
            && key.trim() == "name"
        {
            let name = value.trim().split(['"', '\'']).nth(1)?;
            let is_one = |c: char| is_letter(c) || c == '-' || c == '_';
            return Some(name).filter(|name| name.chars().all(is_one));
        }
    }
    None
}

/// The start of every command in a workspace.
fn cargo_test(workspace: &str) -> String {
    match workspace {
        "" => "cargo test".to_string(),
        dir => {
            let manifest = quoted(&format!("{dir}/Cargo.toml"));
            format!("cargo test --manifest-path {manifest}")
        }
    }
}

fn cargo(manifests: &Manifests, workspace: &str, build: &Build) -> Vec<String> {
    let start = cargo_test(workspace);
    if build.is_everything {
        return vec![format!("{start} --workspace --all-targets")];
    }
    // By package and target, with the names of the tests, or none for all of them.
    let mut targets: BTreeMap<(String, String), Option<BTreeSet<&str>>> = BTreeMap::new();
    for of in &build.files {
        let dir = manifests.above(of.file, &["Cargo.toml"]).next();
        let dir = dir.unwrap_or("");
        let manifest = manifests.text(dir, "Cargo.toml").unwrap_or_default();
        let package =
            package_name(&manifest).map_or(String::new(), |name| format!(" -p {}", quoted(name)));
        let inside = below(dir, of.file);
        let parts: Vec<&str> = inside.split('/').collect();
        let has = |name: &str| manifests.root.join(dir).join(name).is_file();
        let has_lib = has("src/lib.rs");
        // One that the manifest names can be anywhere.
        let says_where = ["[[test]]", "[lib]", "[[bin]]"]
            .iter()
            .any(|table| manifest.contains(table));
        let target = match parts[..] {
            _ if says_where => String::new(),
            ["tests", file] => format!(" --test {}", quoted(file.trim_end_matches(".rs"))),
            ["tests", dir, "main.rs"] => format!(" --test {}", quoted(dir)),
            ["src", "main.rs"] | ["src", "bin", ..] => " --bins".to_string(),
            ["src", ..] if has_lib && !has("src/main.rs") => " --lib".to_string(),
            ["src", ..] if has_lib => " --lib --bins".to_string(),
            ["src", ..] => " --bins".to_string(),
            _ => String::new(),
        };
        let named = targets
            .entry((package, target))
            .or_insert_with(|| Some(BTreeSet::new()));
        let is_whole_target = of.names.len() == of.total && matches!(parts[..], ["tests", _]);
        let names = of
            .names
            .iter()
            .filter_map(|key| key.split_once("::"))
            .map(|(_, name)| name);
        match named {
            Some(all) if !is_whole_target => {
                all.extend(names);
                if all.len() > NAMED {
                    *named = None;
                }
            }
            _ => *named = None,
        }
    }
    // Without a target it is all of the package, whatever else there is of it.
    let has_no_target = |of: &str| targets.get(&(of.into(), String::new())) == Some(&None);
    let mut whole: BTreeMap<&str, String> = BTreeMap::new();
    let mut commands = Vec::new();
    for ((package, target), names) in &targets {
        match names {
            _ if has_no_target(package) => drop(whole.entry(package).or_default()),
            None => whole.entry(package).or_default().push_str(target),
            // The runner takes a part of the name, which here is all of it but the module
            // that its file is.
            Some(names) => {
                let start = format!("{start}{package}{target} -- ");
                commands.extend(in_parts(
                    (&start, ""),
                    " ",
                    names.iter().map(|name| quoted(name)),
                ));
            }
        }
    }
    let whole = whole
        .into_iter()
        .map(|(package, targets)| format!("{start}{package}{targets}"));
    whole.chain(commands).collect()
}

/// The examples in documentation are tests that no symbol stands for.
fn documentation(
    index: &AstIndex,
    manifests: &Manifests,
    builds: &BTreeMap<(&str, &str), Build>,
) -> Vec<(String, String)> {
    let documented = index.search_symbols_and_text("/// ```", usize::MAX);
    let files = documented.iter().map(|hit| hit.file_path.as_str());
    let of_rust = files.filter(|file| file.ends_with(".rs") && can_be_said(file));
    let workspaces: BTreeSet<(&str, &str)> = of_rust
        .filter_map(|file| manifests.build_of(file))
        .collect();
    let everything = builds.iter().filter(|(_, build)| build.is_everything);
    let workspaces: BTreeSet<&str> = everything
        .map(|(build, _)| build)
        .chain(&workspaces)
        .map(|(_, workspace)| *workspace)
        .collect();
    let command = |of: &str| format!("{} --workspace --doc", cargo_test(of));
    workspaces
        .into_iter()
        .map(|workspace| (workspace.to_string(), command(workspace)))
        .collect()
}

fn pytest(build: &Build) -> Vec<String> {
    if build.is_everything {
        return vec!["python -m pytest".into()];
    }
    let arguments = build
        .files
        .iter()
        .flat_map(|of| match of.names.len() == of.total {
            true => vec![quoted(of.file)],
            false => of.names.iter().map(|name| quoted(name)).collect(),
        });
    in_parts(("python -m pytest ", ""), " ", arguments)
}

fn go(module: &str, build: &Build) -> Vec<String> {
    let start = match module {
        "" => "go test".to_string(),
        module => format!("go -C {} test", quoted(module)),
    };
    if build.is_everything {
        return vec![format!("{start} ./...")];
    }
    let mut packages: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for of in &build.files {
        let dir = of.file.rsplit_once('/').map_or("", |(dir, _)| dir);
        let names = of.names.iter().filter_map(|key| key.rsplit_once("::"));
        let package = packages.entry(below(module, dir)).or_default();
        package.extend(names.map(|(_, name)| name));
    }
    let run = |(package, names): (&str, BTreeSet<&str>)| {
        let package = match package {
            "" => ".".to_string(),
            package => quoted(&format!("./{package}")),
        };
        let names: Vec<&str> = names.into_iter().collect();
        let run = format!("{start} {package} -run \"^({})$\"", names.join("|"));
        // Too many names are none.
        match run.len() > LONGEST {
            true => format!("{start} {package}"),
            false => run,
        }
    };
    packages.into_iter().map(run).collect()
}

/// A runner of JavaScript: the package that a manifest names, what a test imports from it, and
/// how it is started.
struct Runner {
    package: &'static str,
    module: &'static str,
    start: &'static str,
}

/// The first of those that a manifest names has the tests that do not say whose they are. One
/// that starts a browser comes after those that do not.
const RUNNERS: [Runner; 6] = {
    const fn of(package: &'static str, module: &'static str, start: &'static str) -> Runner {
        Runner {
            package,
            module,
            start,
        }
    }
    [
        of("vitest", "vitest", "npx vitest run"),
        of("jest", "@jest/globals", "npx jest"),
        of("mocha", "mocha", "npx mocha"),
        of("jasmine", "jasmine", "npx jasmine"),
        of("node:test", "node:test", "node --test"),
        of(PLAYWRIGHT, PLAYWRIGHT, "npx playwright test"),
    ]
};
const PLAYWRIGHT: &str = "@playwright/test";

/// By file, which is what all of these runners take. One project can have two of them, and
/// neither can run what is written for the other.
fn script(manifests: &Manifests, dir: &str, build: &Build) -> Vec<String> {
    let manifest = manifests.text(dir, "package.json").unwrap_or_default();
    let named = |runner: &Runner| manifest.contains(&format!("\"{}\"", runner.package));
    let of_manifest = RUNNERS.iter().position(named);
    let of_node = RUNNERS.iter().position(|one| one.package == "node:test");
    let of_browser = RUNNERS.iter().position(|one| one.package == PLAYWRIGHT);
    let in_browser = browser_tests(manifests, dir);
    let mut by_runner: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for of in &build.files {
        let text = manifests.index.manifest(of.file).unwrap_or_default();
        let own = RUNNERS.iter().position(|one| imports(&text, one.module));
        let is_there = |tests: &String| of.file.starts_with(tests.as_str());
        let runner = own
            .or(of_browser.filter(|_| in_browser.iter().any(is_there)))
            .or(of_manifest)
            .or(of_node);
        let files = by_runner.entry(runner.unwrap_or_default()).or_default();
        files.push(quoted(below(dir, of.file)));
    }
    let at = match dir {
        "" => String::new(),
        dir => format!("cd {} && ", quoted(dir)),
    };
    let commands = by_runner.into_iter().flat_map(|(runner, files)| {
        let start = format!("{at}{} ", RUNNERS[runner].start);
        in_parts((&start, ""), " ", files.into_iter())
    });
    commands.collect()
}

/// Whether a script says that it imports this module.
fn imports(text: &str, module: &str) -> bool {
    ['\'', '"'].iter().any(|quote| {
        let written = format!("{quote}{module}{quote}");
        text.match_indices(&written).any(|(at, _)| {
            let before = text[..at].trim_end();
            let before = before.strip_suffix('(').unwrap_or(before);
            ["from", "import", "require"]
                .iter()
                .any(|word| before.ends_with(word))
        })
    })
}

/// The directories that the configuration of Playwright in `dir` says its tests are in, each
/// with a slash at its end.
fn browser_tests(manifests: &Manifests, dir: &str) -> Vec<String> {
    let mut found = Vec::new();
    for ext in ["ts", "js", "mts", "mjs", "cts", "cjs"] {
        let Some(config) = manifests.text(dir, &format!("playwright.config.{ext}")) else {
            continue;
        };
        for part in config.split("testDir").skip(1) {
            // `testDir: './e2e'`, and `testDir: path.join(__dirname, 'e2e')`.
            let part = part.split(['\n', '}']).next().unwrap_or("");
            let Some(tests) = part.split(['\'', '"', '`']).nth(1) else {
                continue;
            };
            let tests = tests.trim_start_matches("./").trim_end_matches('/');
            // The whole package says nothing about one file in it.
            if !matches!(tests, "" | ".") {
                let tests = format!("{dir}/{tests}/");
                found.push(tests.trim_start_matches('/').to_string());
            }
        }
    }
    found
}
