//! For which tests a service file counts.
//!
//! A file below `META-INF/services` is read by every JVM that has it on its class path. Who
//! depends on a module has its main resources, and that can be anybody. Its test resources are
//! for its own tests and for those of the modules that take them in, which their manifests say
//! and the directory does not: 52 `pom.xml` of async-test-lib name the one of another module.
//!
//! So the texts of the builds are looked through for what the module goes by, and then for what
//! those go by that say it. A doubt is for whoever the text speaks for, and they count as well.

use crate::commands::Manifests;
use crate::commands::jvm::{
    BUILDS, MOST_PARENTS, SETTINGS, included, joined, up_from, without_comments,
};
use crate::git::git;
use axiom_ast::AstIndex;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Bound;
use std::path::Path;
use std::sync::Arc;

const TEST_RESOURCES: &str = "src/test/resources";
/// How a file ends that a plugin of Gradle can be written in.
const PLUGIN_CODE: [&str; 5] = [".gradle", ".groovy", ".java", ".kt", ".kts"];
/// Builds of which it is not looked at whose class path they put together.
const OTHER_BUILDS: [&str; 8] = [
    "BUCK",
    "BUILD",
    "BUILD.bazel",
    "build.mill",
    "build.sbt",
    "build.sc",
    "build.xml",
    "project.clj",
];
/// What Maven itself gives a value to. None of these is the name of a module.
const OF_MAVEN: [&str; 10] = [
    "basedir",
    "env.",
    "java.",
    "maven.",
    "os.",
    "pom.",
    "project.",
    "session.",
    "settings.",
    "user.",
];
/// How the elements end that have a path in them.
const IS_A_PLACE: [&str; 7] = ["irectory", "dir", "Dir", "ath", "lement", "ource", "ile"];
/// The elements that say what something is and take nothing in.
const OF_WHAT_IT_IS: [&str; 9] = [
    "connection",
    "description",
    "developerConnection",
    "groupId",
    "id",
    "name",
    "tag",
    "url",
    "version",
];
/// The types of a dependency that are the main code of a module.
const A_JAR: [&str; 6] = ["bundle", "ejb", "jar", "maven-plugin", "pom", "war"];
/// A script of Gradle with none of these takes in what a project gives to anybody, which is its
/// jar: more than that has to be asked for by a variant, a name of an artifact or a place.
const TAKES_MORE: [&str; 9] = [
    "attribute",
    "capabilities",
    "classifier",
    "configuration",
    "requirecapability",
    "targetconfiguration",
    "testclasses",
    "testjar",
    "tests",
];
/// Where the resources of tests are, before and after a build.
const OF_TESTS: [&str; 3] = ["test/resources", "resources/test", "test-classes"];
/// How many names with a property in them are looked at one by one.
const MOST_PARTIAL: usize = 1_000;
/// How many steps are taken for all services together, where the largest of async-test-lib needs 112,000.
/// Past that a service counts for every test.
const MOST_STEPS: usize = 20_000_000;

/// The files of a tree that say which services there are and who has them.
#[derive(Debug, Default)]
pub(crate) struct Services {
    services: Vec<String>,
    /// The manifests and scripts of builds, and code that can be of a plugin for one.
    builds: Vec<String>,
}

impl Services {
    /// Asks git once, which walks the whole tree for what is new. That took 1.4 of the 1.9 s
    /// that all of this needs on a tree of 3,300 files.
    pub(crate) fn of(root: &Path) -> Result<Self, String> {
        let mut args = vec![
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ];
        args.extend(["--", ":(glob)**/META-INF/services/*"]);
        let others = OTHER_BUILDS.map(|name| format!(":(glob)**/{name}"));
        args.extend(others.iter().map(String::as_str));
        args.extend([":(glob)**/pom.xml", ":(glob)**/*.versions.toml"]);
        let of_code = PLUGIN_CODE.map(|end| format!(":(glob)**/*{end}"));
        args.extend(of_code.iter().map(String::as_str));
        let listed = git(root, &args)?;
        let paths = listed.split('\0').filter(|path| !path.is_empty());
        let is_service = |path: &&str| path.rsplit('/').nth(1) == Some("services");
        let (services, builds): (Vec<&str>, Vec<&str>) = paths.partition(is_service);
        let owned = |mut paths: Vec<&str>| {
            paths.sort_unstable();
            paths.into_iter().map(str::to_string).collect()
        };
        Ok(Self {
            services: owned(services),
            builds: owned(builds),
        })
    }

    /// Tells the index which types a `ServiceLoader` finds, and for which tests. No source has
    /// that.
    pub(crate) fn provide(&self, root: &Path, index: &AstIndex) {
        let module_of = |path: &str| -> Option<String> {
            let (directory, _) = path.rsplit_once('/')?;
            let resources = directory.strip_suffix("/META-INF/services")?;
            let module = resources.strip_suffix(TEST_RESOURCES)?;
            let is_whole = module.is_empty() || module.ends_with('/');
            is_whole.then(|| module.trim_end_matches('/').to_string())
        };
        let modules = self.services.iter().filter_map(|path| module_of(path));
        let modules: BTreeSet<String> = modules.collect();
        let mut files: HashMap<&str, Arc<Vec<String>>> = HashMap::new();
        if !modules.is_empty() {
            let builds = Builds::of(root, index, &self.builds, &modules);
            let mut left = MOST_STEPS;
            for module in &modules {
                if let Some(found) = builds.with_tests_of(module, &mut left) {
                    files.insert(module, Arc::new(found));
                }
            }
        }
        for path in &self.services {
            let service = last(path);
            let text = index.manifest(path).unwrap_or_default();
            let types = text.lines().filter_map(|line| line.split('#').next());
            let types = types.map(str::trim).filter(|name| !name.is_empty());
            match module_of(path).and_then(|module| files.get(module.as_str())) {
                Some(files) => index.provides_in(service, types, files),
                None => index.provides(service, types),
            }
        }
    }
}

/// A name without what one of a module can differ in: `test-kit` is `projects.testKit` in a
/// build file of Gradle.
fn plain(name: &str) -> String {
    let letters = name.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// Whether a directory is this one or below it.
fn is_in(dir: &str, above: &str) -> bool {
    let rest = dir.strip_prefix(above);
    above.is_empty() || rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// What a module could be meant by in a text.
#[derive(Default)]
struct Names {
    words: HashSet<String>,
    /// How a name starts and ends that has a property in it.
    partial: Vec<(String, String)>,
    /// The properties that are all of a name or a part of a path.
    asks: HashSet<String>,
}

/// The paths in a text, as seen from the module that it is read for.
#[derive(Default)]
struct Paths {
    /// Those that lead out of it, and those to the resources of tests.
    up: Vec<String>,
    /// Whether one is to test resources of which it is not to be told whose they are.
    is_open: bool,
    /// Whether one is to those of the module.
    has_own: bool,
}

/// What one text says.
#[derive(Default)]
struct Says {
    /// Where it can take in more of a module than its jar.
    firm: Names,
    /// Where it is a dependency, or says what something is called. No test resource is in a
    /// jar, unless who has them puts them there.
    loose: Names,
    paths: Paths,
    /// The elements in it, which is where a `pom.xml` gives a property its value.
    sets: HashSet<String>,
    /// Whether it takes in test resources that are not to be told.
    is_open: bool,
    /// Whether it goes through the projects of Gradle for what they put out.
    takes_projects: bool,
    /// Whether it does something with the test resources of the module that it is for.
    has_own: bool,
}

/// Whose class path a text can add to.
enum For {
    /// The module in this directory.
    Module(String),
    /// The projects of Gradle from this directory on.
    Projects(String),
    Everybody,
}

struct Part {
    of: For,
    /// Whether something that is said for it can mean any module, in the same two ways.
    is_open: bool,
    is_loosely_open: bool,
}

/// What a text says and the parts that it counts for, which are many for a parent.
struct Text {
    says: Says,
    takes_projects: bool,
    has_own: bool,
    parts: Vec<usize>,
}

/// The texts by what they name.
#[derive(Default)]
struct Named {
    /// Those that say a name that a module goes by.
    by_word: HashMap<String, Vec<usize>>,
    /// Those that say one with a property in it, by its start and its end.
    in_part: HashMap<(String, String), Vec<usize>>,
}

/// What the builds of a tree say. Each list is by its text, and with_tests_of goes to each text,
/// part and directory once: 10,000 modules can have one parent that names 10,000 others.
struct Builds<'a> {
    parts: Vec<Part>,
    texts: Vec<Text>,
    firm: Named,
    loose: Named,
    /// The parts with a path to the test resources of a module, by that path.
    by_path: HashMap<String, Vec<usize>>,
    /// What each module goes by, by its directory.
    names: BTreeMap<String, BTreeSet<String>>,
    /// Those that Gradle builds, and where a build of it starts. That one is `:` to the others.
    projects: BTreeSet<String>,
    roots: BTreeSet<String>,
    /// Whether a project can go by another name than its directory.
    has_other_names: bool,
    files: Files<'a>,
}

/// The files of the index by the module that they are in.
struct Files<'a> {
    index: &'a AstIndex,
    by_module: HashMap<String, Vec<String>>,
    /// Those that no manifest is above. How their tests are run is not known.
    of_none: Vec<String>,
}

impl Says {
    /// What a `pom.xml` says that calls itself `name`.
    fn of_maven(pom: &str, name: Option<&str>) -> Self {
        let mut says = Self::default();
        // Naming a module to build it or to say its version takes nothing in.
        let mut inside: Option<&str> = None;
        // A dependency or the parent, and whether it is on more than a jar.
        let mut block: Option<(Names, bool)> = None;
        for piece in pom.split('<').skip(1) {
            let (tag, value) = piece.split_once('>').unwrap_or((piece, ""));
            if let Some(of) = inside {
                inside = Some(of).filter(|of| tag.strip_prefix('/') != Some(of));
                continue;
            }
            if matches!(tag, "modules" | "subprojects" | "dependencyManagement") {
                inside = Some(tag);
                continue;
            }
            if matches!(tag, "/dependency" | "/parent")
                && let Some((names, is_firm)) = block.take()
            {
                let all = if is_firm {
                    &mut says.firm
                } else {
                    &mut says.loose
                };
                all.words.extend(names.words);
                all.partial.extend(names.partial);
                all.asks.extend(names.asks);
            }
            if tag.starts_with('/') {
                continue;
            }
            says.sets.insert(tag.to_string());
            if matches!(tag, "dependency" | "parent") {
                block = Some((Names::default(), false));
            }
            let is_loose =
                OF_WHAT_IT_IS.contains(&tag) || (tag == "artifactId" && name == Some(value));
            let names = match &mut block {
                Some((names, is_firm)) => {
                    *is_firm |= match tag {
                        "type" => !A_JAR.contains(&value),
                        tag => matches!(tag, "classifier" | "systemPath"),
                    };
                    names
                }
                None if is_loose => &mut says.loose,
                None => &mut says.firm,
            };
            let is_place = tag == "artifactId"
                || value.contains(['/', '\\'])
                || IS_A_PLACE.iter().any(|end| tag.ends_with(end));
            let attributes = &piece[tag.find('=').unwrap_or(tag.len())..];
            names.add(attributes, is_place.then_some("${"), &mut says.paths);
            says.has_own |= tag == "shadeTestJar" || value.contains("testOutputDirectory");
        }
        let asks = says.firm.asks.len().max(says.loose.asks.len());
        says.is_open = says.paths.is_open || asks > MOST_PARTIAL;
        says.has_own |= says.paths.has_own;
        says
    }

    /// What a script of Gradle says, or the code of a plugin for it.
    fn of_gradle(text: &str) -> Self {
        let all: HashSet<String> = words_of(text).collect();
        let has = |words: &[&str]| words.iter().any(|word| all.contains(*word));
        let says_one_of = |parts: &[&str]| parts.iter().any(|part| text.contains(part));
        let names_them = says_one_of(&OF_TESTS);
        let goes_through = has(&["allprojects", "subprojects"]);
        let takes_output = has(&["output"]);
        // Its own source sets have nothing in front.
        let of_others = goes_through || says_one_of(&[".sourceSets", "SourceSetContainer"]);
        let mut says = Self {
            takes_projects: takes_output && goes_through,
            has_own: takes_output || names_them,
            ..Self::default()
        };
        // A project is named in a string, or by `projects.testKit`. Many are called `kotlin` or
        // `java`, and as a word of the script that is a plugin.
        let mut names = Names::default();
        for string in strings_of(text) {
            names.add(string, Some("$"), &mut says.paths);
        }
        for (at, start) in text.match_indices("projects.") {
            let path = &text[at + start.len()..];
            let in_path = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
            let end = path.find(|c| !in_path(c)).unwrap_or(path.len());
            names.words.extend(path[..end].split('.').map(plain));
        }
        // No script says what a value of it is.
        names.asks.clear();
        says.is_open = says.paths.is_open;
        // Which of its names each of these words is for is not to be told.
        match names_them || has(&TAKES_MORE) || (takes_output && of_others) {
            true => says.firm = names,
            false => says.loose = names,
        }
        says
    }

    /// What the script of another build says, of which nothing is known.
    fn of_other(text: &str) -> Self {
        let mut says = Self::default();
        says.firm.words = words_of(text).collect();
        says
    }
}

fn words_of(text: &str) -> impl Iterator<Item = String> {
    let words = text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
    words.filter(|word| !word.is_empty()).map(plain)
}

/// What is in the quotes of a script. One quote closes on its line, and three where three are.
fn strings_of(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'']) {
        let quotes = &rest[at..];
        let three = ["\"\"\"", "'''"]
            .into_iter()
            .find(|three| quotes.starts_with(three));
        let quote = three.unwrap_or(&quotes[..1]);
        let string = &quotes[quote.len()..];
        let line = match three {
            Some(_) => string,
            None => string.split('\n').next().unwrap_or(string),
        };
        let mut from = 0;
        let end = loop {
            let Some(end) = line[from..].find(quote).map(|end| from + end) else {
                break line.len();
            };
            if three.is_some() || !line[..end].ends_with('\\') {
                break end;
            }
            from = end + 1;
        };
        found.push(&line[..end]);
        rest = string.get(end + quote.len()..).unwrap_or("");
    }
    found
}

/// The rest of a path that starts from the directory of its module, or from what is built there.
fn from_own(path: &str) -> Option<&str> {
    let own = [
        "${project.basedir}",
        "${basedir}",
        "${projectDir}",
        "$projectDir",
        "${buildDir}",
        "$buildDir",
    ];
    let rest = own.iter().find_map(|own| path.strip_prefix(own));
    rest.or_else(|| Some(path.strip_prefix("${project.build.")?.split_once('}')?.1))
}

impl Names {
    /// Adds the words of a value. A path that stays in its module names no other one, or each
    /// `src/main/kotlin` is the module `kotlin`. A property starts with `property`, and
    /// counts in what can be a name or a path.
    fn add(&mut self, value: &str, property: Option<&str>, paths: &mut Paths) {
        let parts = value.split(|c: char| c.is_whitespace() || ":;,\"'=>()".contains(c));
        // Of a URL that has the host first.
        for part in parts.filter(|part| !part.is_empty() && !part.starts_with("//")) {
            let part = part.replace('\\', "/");
            let own = from_own(&part).map(|rest| rest.trim_start_matches('/'));
            let path = own.unwrap_or(&part);
            if own.is_some() || path.contains('/') {
                let is_test = OF_TESTS.iter().any(|of_tests| path.contains(of_tests));
                // From the root of the build or of the disk, or put together.
                let is_unknown = path.contains('$') || path.starts_with('/');
                let leads_up = path.contains("..");
                paths.is_open |= is_test && is_unknown;
                if !is_unknown && (is_test || leads_up) {
                    paths.up.push(path.to_string());
                }
                if !is_unknown && !leads_up {
                    paths.has_own |= is_test;
                    continue;
                }
            }
            for word in path.split('/').filter(|word| !word.is_empty()) {
                self.add_word(word, property);
            }
        }
    }

    fn add_word(&mut self, word: &str, property: Option<&str>) {
        let Some((start, _)) = word.split_once(property.unwrap_or("${")) else {
            self.words.insert(plain(word));
            return;
        };
        let rest = &word[start.len() + 1..];
        // `${group:name:jar}` is an artifact, and its name is a word of its own.
        let name = match rest.strip_prefix('{') {
            Some(rest) => rest.split_once('}').map(|(name, _)| name),
            None => rest.split(|c: char| !c.is_alphanumeric()).next(),
        };
        let Some(name) = name.filter(|_| property.is_some()) else {
            return;
        };
        let end = match rest.rsplit_once(['}', '$']) {
            Some((_, end)) => end,
            None => &rest[name.len()..],
        };
        let (start, end) = (plain(start), plain(end));
        if !start.is_empty() || !end.is_empty() {
            self.partial.push((start, end));
        } else if !OF_MAVEN.iter().any(|known| name.starts_with(known)) {
            self.asks.insert(name.to_string());
        }
    }
}

impl Named {
    fn add(&mut self, names: Names, text: usize, known: &HashSet<String>) {
        for word in names.words.into_iter().filter(|word| known.contains(word)) {
            self.by_word.entry(word).or_default().push(text);
        }
        for ends in names.partial {
            self.in_part.entry(ends).or_default().push(text);
        }
    }

    /// The texts that name this one, or can.
    fn texts_with(&self, name: &str) -> impl Iterator<Item = usize> {
        let fits = |(start, end): &(String, String)| {
            let is_long_enough = name.len() >= start.len() + end.len();
            is_long_enough && name.starts_with(start) && name.ends_with(end)
        };
        let in_part = self.in_part.iter().filter(move |(ends, _)| fits(ends));
        let in_part = in_part.flat_map(|(_, texts)| texts);
        let whole = self.by_word.get(name).into_iter().flatten();
        whole.chain(in_part).copied()
    }
}

impl<'a> Builds<'a> {
    /// Reads the manifests among the files. `also` are directories to know as modules, whether
    /// they have one or not: another module can take in one that has none.
    fn of(root: &Path, index: &'a AstIndex, files: &[String], also: &BTreeSet<String>) -> Self {
        let manifests = Manifests::of(index, root);
        manifests.look_ahead(files.iter().cloned().collect());
        let mut found = Self {
            parts: Vec::new(),
            texts: Vec::new(),
            firm: Named::default(),
            loose: Named::default(),
            by_path: HashMap::new(),
            names: also
                .iter()
                .map(|dir| (dir.clone(), BTreeSet::new()))
                .collect(),
            projects: BTreeSet::new(),
            roots: BTreeSet::new(),
            has_other_names: false,
            files: Files {
                index,
                by_module: HashMap::new(),
                of_none: Vec::new(),
            },
        };
        let mut poms: HashMap<String, usize> = HashMap::new();
        // Where the code of a plugin is, and the build that has it.
        let mut plugins: BTreeSet<(String, &str)> = BTreeSet::new();
        for path in files {
            let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
            let is_of_plugin = |dir: &str| dir == "buildSrc" || dir.ends_with("/buildSrc");
            let mut slashes = path.match_indices('/').map(|(at, _)| at);
            if let Some(at) = slashes.find(|at| is_of_plugin(&path[..*at])) {
                let build = path[..at].strip_suffix("buildSrc").unwrap_or("");
                plugins.insert((path[..=at].to_string(), build.trim_end_matches('/')));
                continue;
            }
            if file == "pom.xml" {
                let (all, _) = manifests.poms_of(path);
                let names = found.names.entry(dir.to_string()).or_default();
                names.extend(all.first().and_then(|pom| pom.name.clone()));
                let texts = all.iter().map(|pom| {
                    let known = poms.entry(pom.path.clone());
                    *known.or_insert_with(|| {
                        found.text(Says::of_maven(&pom.text, pom.name.as_deref()))
                    })
                });
                let texts = texts.collect();
                found.add(For::Module(dir.to_string()), texts);
                continue;
            }
            let is_script = file.ends_with(".gradle") || file.ends_with(".gradle.kts");
            if !is_script && PLUGIN_CODE.iter().any(|end| file.ends_with(end)) {
                continue;
            }
            let text = manifests
                .text(dir, file)
                .map(|text| without_comments(&text));
            if SETTINGS.contains(&file) {
                found.roots.insert(dir.to_string());
                let Some(text) = text else {
                    found.add(For::Projects(dir.to_string()), Vec::new());
                    continue;
                };
                for path in included(&text) {
                    let own = joined(dir, &path.replace(':', "/"));
                    found.names.entry(own.clone()).or_default();
                    found.projects.insert(own);
                }
                found.has_other_names |= text.contains("projectDir");
                let mut named = text.split("rootProject.name").skip(1);
                if let Some(name) = named
                    .next()
                    .and_then(|rest| strings_of(rest).first().copied())
                {
                    let names = found.names.entry(dir.to_string()).or_default();
                    names.extend((!name.contains('$')).then(|| name.to_string()));
                }
                for build in text.split("includeBuild").skip(1) {
                    let at = build.split(['"', '\'']).nth(1);
                    let at = at.and_then(|at| up_from(dir, at));
                    let at = match at.as_deref() {
                        // The build that this one is a part of has its projects beside it.
                        Some("") => "src/main/".to_string(),
                        Some(at) => format!("{at}/"),
                        None => String::new(),
                    };
                    let from = files.partition_point(|path| *path < at);
                    let first = files.get(from).filter(|path| path.starts_with(&at));
                    if at.is_empty() || first.is_none() {
                        // It is not in the tree, or its place is worked out.
                        found.add(For::Projects(dir.to_string()), Vec::new());
                        continue;
                    }
                    plugins.insert((at, dir));
                }
                continue;
            }
            let of = match file {
                file if BUILDS.contains(&file) => {
                    found.names.entry(dir.to_string()).or_default();
                    found.projects.insert(dir.to_string());
                    For::Projects(dir.to_string())
                }
                file if OTHER_BUILDS.contains(&file) => For::Everybody,
                _ => For::Projects(String::new()),
            };
            let says = text.map(|text| match of {
                For::Everybody => Says::of_other(&text),
                _ => Says::of_gradle(&text),
            });
            let text = says.map(|says| found.text(says));
            found.add(of, text.into_iter().collect());
        }
        // What a plugin adds is for whichever project of that build applies it.
        let mut code: BTreeSet<(&String, &str)> = BTreeSet::new();
        for (dir, build) in &plugins {
            let from = files.partition_point(|path| path < dir);
            let own = files[from..]
                .iter()
                .take_while(|path| path.starts_with(dir));
            let own = own.filter(|path| PLUGIN_CODE.iter().any(|end| path.ends_with(end)));
            code.extend(own.map(|path| (path, *build)));
        }
        for (path, build) in code {
            let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
            let text = manifests.text(dir, file);
            let text = text.map(|text| found.text(Says::of_gradle(&text)));
            let of = For::Projects(build.to_string());
            found.add(of, text.into_iter().collect());
        }
        found.look_up(also);
        found
    }

    fn text(&mut self, says: Says) -> usize {
        self.texts.push(Text {
            takes_projects: says.takes_projects,
            has_own: says.has_own,
            says,
            parts: Vec::new(),
        });
        self.texts.len() - 1
    }

    /// Adds who these texts are for. What cannot be read has none, and can say anything.
    fn add(&mut self, of: For, texts: Vec<usize>) {
        let says = || texts.iter().map(|text| &self.texts[*text].says);
        let is_set = |property: &String| says().any(|one| one.sets.contains(property));
        let asks = |names: &Names| !names.asks.iter().all(is_set);
        // With so many above it there can be more that were not read.
        let is_unread = texts.is_empty() || texts.len() == MOST_PARENTS;
        let is_open = is_unread || says().any(|one| one.is_open || asks(&one.firm));
        let is_loosely_open = is_open || says().any(|one| asks(&one.loose));
        for text in texts {
            self.texts[text].parts.push(self.parts.len());
        }
        self.parts.push(Part {
            of,
            is_open,
            is_loosely_open,
        });
    }

    /// Works out which texts say what a module goes by, and where the paths in them lead.
    fn look_up(&mut self, also: &BTreeSet<String>) {
        for (dir, names) in &mut self.names {
            if !dir.is_empty() {
                names.insert(last(dir).to_string());
            }
        }
        let names = self.names.values().flatten();
        let known: HashSet<String> = names.map(|name| plain(name)).collect();
        let resources = also.iter().map(|dir| joined(dir, TEST_RESOURCES));
        let resources: HashSet<String> = resources.collect();
        for (i, text) in self.texts.iter_mut().enumerate() {
            let says = std::mem::take(&mut text.says);
            self.firm.add(says.firm, i, &known);
            self.loose.add(says.loose, i, &known);
            for part in &text.parts {
                let (For::Module(from) | For::Projects(from)) = &self.parts[*part].of else {
                    continue;
                };
                let paths = says.paths.up.iter().filter_map(|up| up_from(from, up));
                for path in paths.filter(|path| resources.contains(path)) {
                    self.by_path.entry(path).or_default().push(*part);
                }
            }
        }
        for file in self.files.index.files() {
            let mut above = Some(file.as_str());
            let mut dirs = std::iter::from_fn(|| {
                let dir = above?.rsplit_once('/').map_or("", |(dir, _)| dir);
                above = (!dir.is_empty()).then_some(dir);
                Some(dir)
            });
            let module = dirs.find(|dir| self.names.contains_key(*dir));
            match module.map(str::to_string) {
                Some(dir) => self.files.by_module.entry(dir).or_default().push(file),
                None => self.files.of_none.push(file),
            }
        }
    }

    /// The files whose tests have the test resources of a module on their class path. Nothing
    /// when there is no telling, or not in the steps that are left.
    fn with_tests_of(&self, module: &str, left: &mut usize) -> Option<Vec<String>> {
        let mut takes = |steps: usize| {
            *left = left.saturating_sub(steps);
            (*left > 0).then_some(())
        };
        takes(self.parts.len() + self.texts.len())?;
        let is_much = |named: &Named| named.in_part.len() > MOST_PARTIAL;
        if is_much(&self.firm) || is_much(&self.loose) {
            return None;
        }
        let module = self.names.get_key_value(module)?.0.as_str();
        // Which modules have them, and whether who depends on it gets them as well. That is so
        // for the first one when a text for it does something with them, and for any other.
        let mut has: BTreeMap<&str, bool> = BTreeMap::new();
        let speaks_for = |part: &Part| match &part.of {
            For::Module(dir) => dir == module,
            For::Projects(dir) => self.projects.contains(module) && is_in(module, dir),
            For::Everybody => false,
        };
        let has_own = self.texts.iter().filter(|text| text.has_own);
        let passes_on = has_own
            .flat_map(|text| &text.parts)
            .any(|part| speaks_for(&self.parts[*part]));
        let mut waiting = vec![(module, passes_on)];
        let by_path = self.by_path.get(&joined(module, TEST_RESOURCES));
        let mut parts: Vec<usize> = by_path.into_iter().flatten().copied().collect();
        let open = self.parts.iter().enumerate();
        parts.extend(open.filter(|(_, part)| part.is_open).map(|(i, _)| i));
        // What was gone to: parts, texts, the names of modules and what is below a directory.
        let (mut said, mut read) = (HashSet::new(), HashSet::new());
        let (mut asked, mut below) = (HashSet::new(), HashSet::new());
        let mut is_first_that_passes_on = true;
        let mut is_first_project = true;
        while let Some((dir, passes_on)) = waiting.pop() {
            if has.get(dir).is_some_and(|before| *before || !passes_on) {
                continue;
            }
            has.insert(dir, passes_on);
            let mut dirs: Vec<&str> = Vec::new();
            let mut texts: Vec<usize> = Vec::new();
            if passes_on && std::mem::take(&mut is_first_that_passes_on) {
                let open = self.parts.iter().enumerate();
                let open = open.filter(|(_, part)| part.is_loosely_open);
                parts.extend(open.map(|(i, _)| i));
            }
            if self.projects.contains(dir) && std::mem::take(&mut is_first_project) {
                if self.has_other_names && below.insert("") {
                    dirs.extend(self.projects_from(""));
                }
                let through = |i: &usize| self.texts[*i].takes_projects;
                texts.extend((0..self.texts.len()).filter(through));
            }
            if self.roots.contains(dir) && below.insert(dir) {
                takes(self.projects.len())?;
                dirs.extend(self.projects_from(dir));
            }
            for name in &self.names[dir] {
                // `core_${scala.version}` is not written like that by who depends on it.
                if name.contains("${") {
                    return None;
                }
                let name = plain(name);
                if asked.insert((name.clone(), true)) {
                    takes(self.firm.in_part.len())?;
                    texts.extend(self.firm.texts_with(&name));
                }
                if passes_on && asked.insert((name.clone(), false)) {
                    takes(self.loose.in_part.len())?;
                    texts.extend(self.loose.texts_with(&name));
                }
            }
            takes(texts.len())?;
            for text in texts {
                if read.insert(text) {
                    takes(self.texts[text].parts.len())?;
                    parts.extend(&self.texts[text].parts);
                }
            }
            for part in parts.drain(..) {
                if !said.insert(part) {
                    continue;
                }
                match &self.parts[part].of {
                    For::Module(dir) => dirs.push(dir),
                    For::Projects(dir) if below.insert(dir.as_str()) => {
                        takes(self.projects.len())?;
                        dirs.extend(self.projects_from(dir));
                    }
                    For::Projects(_) => {}
                    For::Everybody => return None,
                }
            }
            // What is said for it itself is no way out of it.
            let others = dirs.into_iter().filter(|to| passes_on || *to != module);
            waiting.extend(others.map(|dir| (dir, true)));
        }
        let of_module = has.keys().filter_map(|dir| self.files.by_module.get(*dir));
        let files: Vec<&String> = of_module.flatten().chain(&self.files.of_none).collect();
        // Each is kept, and that costs more than a step.
        takes(files.len().saturating_mul(20))?;
        let mut files: Vec<String> = files.into_iter().cloned().collect();
        files.sort();
        Some(files)
    }

    /// The projects of Gradle in a directory and below it.
    fn projects_from(&self, dir: &str) -> impl Iterator<Item = &str> {
        let start = match dir {
            "" => String::new(),
            dir => format!("{dir}/"),
        };
        let from = (Bound::Included(start.clone()), Bound::Unbounded);
        let below = self.projects.range(from).map(String::as_str);
        let below = below.take_while(move |dir| dir.starts_with(&start));
        let own = self.projects.get(dir).map(String::as_str);
        own.into_iter().chain(below)
    }
}
