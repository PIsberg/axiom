//! How the runners of each language are told which tests to run.

use axiom_ast::AstIndex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How long a command can be. Windows takes 8,191 characters where a script starts it.
const LONGEST: usize = 6_000;
/// How many tests are worth naming.
const NAMED: usize = 50;

/// The tests of one file.
struct OfFile<'a> {
    file: &'a str,
    names: Vec<&'a str>,
    /// Whether that is all there are.
    is_all: bool,
}

/// The commands that run `tests`, and the tests that no runner is known for here. A command
/// can run more than it has to and never less.
pub(crate) fn to_run(
    index: &AstIndex,
    root: &Path,
    tests: &BTreeSet<String>,
    every: &BTreeSet<String>,
) -> (Vec<String>, Vec<String>) {
    let file_of: BTreeMap<&str, String> = every
        .iter()
        .filter_map(|key| Some((key.as_str(), index.file_of_key(key)?)))
        .collect();
    let mut by_file: BTreeMap<&str, (Vec<&str>, usize)> = BTreeMap::new();
    for key in every {
        let Some(file) = file_of.get(key.as_str()) else {
            continue;
        };
        let of_file = by_file.entry(file).or_default();
        of_file.1 += 1;
        if tests.contains(key) {
            of_file.0.push(key);
        }
    }
    let mut by_hand = Vec::new();
    let mut total_of: BTreeMap<&str, usize> = BTreeMap::new();
    let mut by_language: BTreeMap<&str, Vec<OfFile>> = BTreeMap::new();
    for (file, (names, total)) in by_file {
        *total_of.entry(language_of(file)).or_default() += total;
        if names.is_empty() {
            continue;
        }
        if !can_be_said(file) {
            by_hand.extend(names.iter().map(|key| key.to_string()));
            continue;
        }
        let is_all = names.len() == total;
        by_language
            .entry(language_of(file))
            .or_default()
            .push(OfFile {
                file,
                names,
                is_all,
            });
    }

    let mut commands = Vec::new();
    for (language, files) in by_language {
        // A long list that is half of them or more takes longer to read than it saves.
        let (here, all) = (
            files.iter().map(|of| of.names.len()).sum::<usize>(),
            total_of[language],
        );
        let is_everything = here == all || (here > NAMED && 2 * here >= all);
        match language {
            "rs" => commands.extend(cargo(index, root, &files, is_everything)),
            "py" => commands.extend(pytest(&files, is_everything)),
            "go" => commands.extend(go(root, &files, is_everything)),
            "jvm" => commands.extend(jvm(root, &files, is_everything)),
            "script" => commands.extend(script(root, &files)),
            _ => by_hand.extend(
                files
                    .iter()
                    .flat_map(|of| &of.names)
                    .map(|key| key.to_string()),
            ),
        }
    }
    (commands, by_hand)
}

/// Files with one of these are run by the same runner.
fn language_of(file: &str) -> &str {
    match file.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "java" | "kt" | "scala" => "jvm",
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => "script",
        other => other,
    }
}

/// The nearest directory above a file that has one of these files in it, "" for the root.
fn nearest<'a>(root: &Path, file: &'a str, names: &[&str]) -> Option<&'a str> {
    let mut dir = file;
    loop {
        dir = dir.rsplit_once('/').map_or("", |(above, _)| above);
        if names.iter().any(|name| root.join(dir).join(name).is_file()) {
            return Some(dir);
        }
        if dir.is_empty() {
            return None;
        }
    }
}

/// A path below a directory.
fn below<'a>(dir: &str, file: &'a str) -> &'a str {
    match file.strip_prefix(dir) {
        Some(rest) => rest.trim_start_matches('/'),
        None => file,
    }
}

/// Whether a path can stand in a command. An agent runs what it is given, and a repository
/// can have a file called `$(...)`, which a shell runs between quotes as well. No part of it
/// starts with a dash, since a runner that is started further down gets the rest as an
/// option. What runs Java is given a class, between no quotes, so that has to be a name.
fn can_be_said(path: &str) -> bool {
    let is_name = |class: &str| class.chars().all(|c| c.is_alphanumeric() || c == '_');
    (language_of(path) != "jvm" || is_name(class_of(path)))
        && !path.split('/').any(|part| part.starts_with('-'))
        && !path.contains(|c: char| c.is_control() || "$`\"\\!%".contains(c))
}

/// The name of a Java, Kotlin or Scala file, which is that of the class in it.
fn class_of(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.split('.').next().unwrap_or(name)
}

/// A path that can be said, as an argument for a shell.
fn quoted(path: &str) -> String {
    let is_plain = |c: char| c.is_alphanumeric() || "_-./:=@+,".contains(c);
    match path.chars().all(is_plain) {
        true => path.to_string(),
        false => format!("\"{path}\""),
    }
}

/// Commands with as many of the arguments each as there is room for.
fn in_parts(start: &str, between: &str, arguments: impl Iterator<Item = String>) -> Vec<String> {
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
            let is_one = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
            return Some(name).filter(|name| name.chars().all(is_one));
        }
    }
    None
}

fn cargo(index: &AstIndex, root: &Path, files: &[OfFile], is_everything: bool) -> Vec<String> {
    if is_everything {
        return vec![
            "cargo test --workspace --all-targets".into(),
            "cargo test --workspace --doc".into(),
        ];
    }
    // By package and target, with the names of the tests, or none for all of them.
    let mut targets: BTreeMap<(String, String), Option<BTreeSet<&str>>> = BTreeMap::new();
    for of in files {
        let dir = nearest(root, of.file, &["Cargo.toml"]).unwrap_or("");
        let manifest =
            std::fs::read_to_string(root.join(dir).join("Cargo.toml")).unwrap_or_default();
        let package =
            package_name(&manifest).map_or(String::new(), |name| format!(" -p {}", quoted(name)));
        let inside = below(dir, of.file);
        let parts: Vec<&str> = inside.split('/').collect();
        let has_lib = root.join(dir).join("src/lib.rs").is_file();
        // One that the manifest names can be anywhere.
        let says_where = ["[[test]]", "[lib]", "[[bin]]"]
            .iter()
            .any(|table| manifest.contains(table));
        let target = match parts[..] {
            _ if says_where => String::new(),
            ["tests", file] => format!(" --test {}", quoted(file.trim_end_matches(".rs"))),
            ["tests", dir, "main.rs"] => format!(" --test {}", quoted(dir)),
            ["src", "main.rs"] | ["src", "bin", ..] => " --bins".to_string(),
            ["src", ..] if has_lib && !root.join(dir).join("src/main.rs").is_file() => {
                " --lib".to_string()
            }
            ["src", ..] if has_lib => " --lib --bins".to_string(),
            ["src", ..] => " --bins".to_string(),
            _ => String::new(),
        };
        let named = targets
            .entry((package, target))
            .or_insert_with(|| Some(BTreeSet::new()));
        let is_whole_target = of.is_all && matches!(parts[..], ["tests", _]);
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
                let start = format!("cargo test{package}{target} -- ");
                commands.extend(in_parts(&start, " ", names.iter().map(|name| quoted(name))));
            }
        }
    }
    let whole = whole
        .into_iter()
        .map(|(package, targets)| format!("cargo test{package}{targets}"));
    commands.splice(0..0, whole);
    // The examples in documentation are tests that no symbol stands for.
    let documented = index.search_symbols_and_text("/// ```", usize::MAX);
    if documented.iter().any(|hit| hit.file_path.ends_with(".rs")) {
        commands.push("cargo test --workspace --doc".into());
    }
    commands
}

fn pytest(files: &[OfFile], is_everything: bool) -> Vec<String> {
    if is_everything {
        return vec!["python -m pytest".into()];
    }
    let arguments = files.iter().flat_map(|of| match of.is_all {
        true => vec![quoted(of.file)],
        false => of.names.iter().map(|name| quoted(name)).collect(),
    });
    in_parts("python -m pytest ", " ", arguments)
}

fn go(root: &Path, files: &[OfFile], is_everything: bool) -> Vec<String> {
    let mut packages: BTreeMap<(&str, &str), (BTreeSet<&str>, bool)> = BTreeMap::new();
    for of in files {
        let module = nearest(root, of.file, &["go.mod"]).unwrap_or("");
        let dir = of.file.rsplit_once('/').map_or("", |(dir, _)| dir);
        let package = packages
            .entry((module, below(module, dir)))
            .or_insert((BTreeSet::new(), true));
        let names = of
            .names
            .iter()
            .filter_map(|key| key.rsplit_once("::"))
            .map(|(_, name)| name);
        package.0.extend(names);
        package.1 &= of.is_all;
    }
    let start = |module: &str| match module {
        "" => "go test".to_string(),
        module => format!("go -C {} test", quoted(module)),
    };
    if is_everything {
        let modules: BTreeSet<&str> = packages.keys().map(|(module, _)| *module).collect();
        return modules
            .iter()
            .map(|module| format!("{} ./...", start(module)))
            .collect();
    }
    let mut commands = Vec::new();
    for ((module, package), (names, _)) in &packages {
        let package = match *package {
            "" => ".".to_string(),
            package => quoted(&format!("./{package}")),
        };
        let names: Vec<&str> = names.iter().copied().collect();
        let mut run = format!(
            "{} {package} -run \"^({})$\"",
            start(module),
            names.join("|")
        );
        // Benchmarks are run by another flag, and too many names by none.
        if run.len() > LONGEST {
            run = format!("{} {package}", start(module));
        }
        commands.push(run);
    }
    commands
}

/// By class: the graph goes by types there, and so does what is selected.
fn jvm(root: &Path, files: &[OfFile], is_everything: bool) -> Vec<String> {
    const GRADLE: [&str; 4] = [
        "settings.gradle",
        "settings.gradle.kts",
        "build.gradle",
        "build.gradle.kts",
    ];
    let mut builds: BTreeMap<(&str, &str), BTreeSet<String>> = BTreeMap::new();
    let mut commands = Vec::new();
    for of in files {
        // The outermost, since a module is built with those that it needs.
        let outermost = |names: &[&str]| {
            let mut found = nearest(root, of.file, names)?;
            while let Some(above) = nearest(root, found, names).filter(|above| *above != found) {
                found = above;
            }
            Some(found)
        };
        let build = outermost(&["pom.xml"]).map(|dir| ("mvn", dir));
        let build = build.or_else(|| outermost(&GRADLE).map(|dir| ("gradle", dir)));
        builds
            .entry(build.unwrap_or(("mvn", "")))
            .or_default()
            .insert(class_of(of.file).to_string());
    }
    for ((tool, dir), classes) in builds {
        let at = |flag: &str| match dir {
            "" => String::new(),
            dir => format!(" {flag} {}", quoted(dir)),
        };
        if tool == "mvn" {
            let start = format!("mvn{} test", at("-f"));
            if is_everything {
                commands.push(start);
                continue;
            }
            let start = format!("{start} -Dsurefire.failIfNoSpecifiedTests=false -Dtest=");
            commands.extend(in_parts(&start, ",", classes.into_iter()));
        } else {
            let start = format!("./gradlew{} test", at("-p"));
            if is_everything {
                commands.push(start);
                continue;
            }
            let classes = classes.iter().map(|class| format!("--tests {class}"));
            commands.extend(in_parts(&format!("{start} "), " ", classes));
        }
    }
    commands
}

/// By file, which is what all of these runners take.
fn script(root: &Path, files: &[OfFile]) -> Vec<String> {
    let mut packages: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for of in files {
        let dir = nearest(root, of.file, &["package.json"]).unwrap_or("");
        packages
            .entry(dir)
            .or_default()
            .push(quoted(below(dir, of.file)));
    }
    let mut commands = Vec::new();
    for (dir, files) in packages {
        let manifest =
            std::fs::read_to_string(root.join(dir).join("package.json")).unwrap_or_default();
        const RUNNERS: [(&str, &str); 5] = [
            ("\"vitest\"", "npx vitest run"),
            ("\"jest\"", "npx jest"),
            ("\"mocha\"", "npx mocha"),
            ("\"@playwright/test\"", "npx playwright test"),
            ("\"jasmine\"", "npx jasmine"),
        ];
        let known = RUNNERS.iter().find(|(name, _)| manifest.contains(name));
        let runner = known.map_or("node --test", |(_, runner)| runner);
        let at = if dir.is_empty() {
            String::new()
        } else {
            format!("cd {} && ", quoted(dir))
        };
        commands.extend(in_parts(&format!("{at}{runner} "), " ", files.into_iter()));
    }
    commands
}
