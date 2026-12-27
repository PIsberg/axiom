//! How the runners of each language are told which tests to run.

use axiom_ast::AstIndex;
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

/// The commands that run `tests`, and the tests that no runner is known for here. A command
/// can run more than it has to and never less. Those of the builds that a changed file is in
/// come first: the others may use what was installed of it, and not what is here.
pub(crate) fn to_run(
    index: &AstIndex,
    root: &Path,
    changed: &[String],
    tests: &BTreeSet<String>,
    every: &BTreeSet<String>,
) -> (Vec<String>, Vec<String>) {
    let by_file = index.by_file(every);
    let manifests = Manifests::of(index, root);
    let mut by_hand = BTreeSet::new();
    let mut by_language: BTreeMap<&str, BTreeMap<(&str, &str), Build>> = BTreeMap::new();
    for (file, all) in &by_file {
        let total = all.len();
        let (names, unsaid): (Vec<&str>, Vec<&str>) = all
            .iter()
            .copied()
            .filter(|key| tests.contains(*key))
            .partition(|key| is_run_by_file(file) || can_be_said(key));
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
            let run = match *tool {
                "cargo" => cargo(&manifests, dir, build),
                "pytest" => pytest(build),
                "go" => go(dir, build),
                "mvn" => maven(dir, build),
                "gradle" => gradle(dir, build),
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
    (commands.collect(), by_hand.into_iter().collect())
}

/// Files with one of these are run by the same runner.
fn language_of(file: &str) -> &str {
    match file.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "java" | "kt" | "scala" => "jvm",
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => "script",
        other => other,
    }
}

/// Whether the runner of a file is told no more than that, or the class it is named after.
fn is_run_by_file(file: &str) -> bool {
    matches!(language_of(file), "jvm" | "script")
}

/// What says how a directory is built, each file read once.
struct Manifests<'a> {
    index: &'a AstIndex,
    root: &'a Path,
    read: RefCell<HashMap<String, Option<Rc<str>>>>,
}

impl<'a> Manifests<'a> {
    fn of(index: &'a AstIndex, root: &'a Path) -> Self {
        Self {
            index,
            root,
            read: RefCell::default(),
        }
    }

    fn text(&self, dir: &str, name: &str) -> Option<Rc<str>> {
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
    fn above<'b>(&'b self, file: &'b str, names: &'b [&'b str]) -> impl Iterator<Item = &'b str> {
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
    fn build_of<'b>(&'b self, file: &'b str) -> Option<(&'static str, &'b str)> {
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
                let settings = &["settings.gradle", "settings.gradle.kts"];
                let builds = &["build.gradle", "build.gradle.kts"];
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
fn below<'a>(dir: &str, file: &'a str) -> &'a str {
    match file.strip_prefix(dir) {
        Some(rest) => rest.trim_start_matches('/'),
        None => file,
    }
}

/// A letter or a digit that is one to every shell. Windows hands an argument to a program in
/// its code page, and these click letters and modifiers become `|`, `!`, quotes and `^` there.
fn is_letter(c: char) -> bool {
    c.is_alphanumeric() && !matches!(c, '\u{1c0}'..='\u{1c3}' | '\u{2b0}'..='\u{2ff}')
}

/// Whether a path, or a test by its key, can stand in a command. An agent runs what it is
/// given, and a repository can have a file called `$(...)`, which a shell runs between quotes
/// as well. This lists what is harmless there and not what is not: PowerShell takes three
/// more characters for a double quote, which a list of the others had missed. No part starts
/// with a dash, since a runner that is started further down gets the rest as an option. What
/// runs Java is given a class, between no quotes, so that has to be a name.
fn can_be_said(path: &str) -> bool {
    let is_name = |class: &str| class.chars().all(|c| is_letter(c) || c == '_');
    (language_of(path) != "jvm" || is_name(class_of(path)))
        && !path.split('/').any(|part| part.starts_with('-'))
        && path
            .chars()
            .all(|c| is_letter(c) || "_-./:=@+, []()".contains(c))
}

/// The name of a Java, Kotlin or Scala file, which is that of the class in it.
fn class_of(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.split('.').next().unwrap_or(name)
}

/// A path that can be said, as an argument for a shell.
fn quoted(path: &str) -> String {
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

/// By class: the graph goes by types there, and so does what is selected.
fn classes<'a>(build: &Build<'a>) -> BTreeSet<&'a str> {
    build.files.iter().map(|of| class_of(of.file)).collect()
}

fn maven(dir: &str, build: &Build) -> Vec<String> {
    let start = match dir {
        "" => "mvn test".to_string(),
        dir => format!("mvn -f {} test", quoted(dir)),
    };
    if build.is_everything {
        return vec![start];
    }
    // A module that has none of them would end the build. Without the quotes PowerShell splits
    // the one at its dot, and cannot read the other for its commas.
    let start = format!("{start} \"-Dsurefire.failIfNoSpecifiedTests=false\" \"-Dtest=");
    let classes = classes(build).into_iter().map(str::to_string);
    in_parts((&start, "\""), ",", classes)
}

fn gradle(dir: &str, build: &Build) -> Vec<String> {
    let start = match dir {
        "" => "./gradlew test".to_string(),
        dir => format!("./gradlew -p {} test", quoted(dir)),
    };
    if build.is_everything {
        return vec![start];
    }
    let classes = classes(build).into_iter();
    let classes = classes.map(|class| format!("--tests {class}"));
    in_parts((&format!("{start} "), ""), " ", classes)
}

/// By file, which is what all of these runners take.
fn script(manifests: &Manifests, dir: &str, build: &Build) -> Vec<String> {
    let manifest = manifests.text(dir, "package.json").unwrap_or_default();
    const RUNNERS: [(&str, &str); 5] = [
        ("\"vitest\"", "npx vitest run"),
        ("\"jest\"", "npx jest"),
        ("\"mocha\"", "npx mocha"),
        ("\"@playwright/test\"", "npx playwright test"),
        ("\"jasmine\"", "npx jasmine"),
    ];
    let known = RUNNERS.iter().find(|(name, _)| manifest.contains(name));
    let runner = known.map_or("node --test", |(_, runner)| runner);
    let at = match dir {
        "" => String::new(),
        dir => format!("cd {} && ", quoted(dir)),
    };
    let files = build.files.iter().map(|of| quoted(below(dir, of.file)));
    in_parts((&format!("{at}{runner} "), ""), " ", files)
}
