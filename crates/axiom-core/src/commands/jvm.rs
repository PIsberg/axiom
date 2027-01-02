//! What Maven and Gradle are told to run, and what their manifests say about it.

use super::{Build, Manifests, below, in_parts, is_letter, quoted, without};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

pub(crate) const SETTINGS: [&str; 2] = ["settings.gradle", "settings.gradle.kts"];
pub(crate) const BUILDS: [&str; 2] = ["build.gradle", "build.gradle.kts"];
/// How many `pom.xml` can inherit from each other. Two that name each other do so for ever.
pub(crate) const MOST_PARENTS: usize = 16;

/// A `pom.xml` without comments and blanks.
pub(crate) struct Pom {
    pub(crate) path: String,
    pub(crate) name: Option<String>,
    pub(crate) text: String,
}

/// What one build is told, and the tests that it is told nothing of.
#[derive(Default)]
pub(super) struct Told<'a> {
    pub commands: Vec<String>,
    pub left: Vec<&'a str>,
    /// Why those are left.
    pub because: Option<&'static str>,
}

/// Who runs a class that is called as an integration test.
#[derive(Clone, Copy)]
enum Runner {
    Surefire,
    Failsafe,
    Nobody,
}

/// Whether Failsafe takes a class by its name and Surefire does not.
pub(crate) fn is_for_failsafe(class: &str) -> bool {
    let is_unit = class.starts_with("Test")
        || ["Test", "Tests", "TestCase"]
            .iter()
            .any(|end| class.ends_with(end));
    let is_later =
        class.starts_with("IT") || ["IT", "ITCase"].iter().any(|end| class.ends_with(end));
    is_later && !is_unit
}

pub(super) fn maven<'a>(manifests: &Manifests, dir: &str, build: &Build<'a>) -> Told<'a> {
    let start = |phase: &str| match dir {
        "" => format!("mvn {phase}"),
        dir => format!("mvn -f {} {phase}", quoted(dir)),
    };
    let mut told = Told::default();
    let (mut units, mut later) = (BTreeSet::new(), BTreeSet::new());
    for of in &build.files {
        let mut runner = None;
        for key in &of.names {
            let class = manifests.index.outer_class(key).to_string();
            let is_unit = !is_for_failsafe(&class);
            let runs = match is_unit {
                true => Runner::Surefire,
                false => *runner.get_or_insert_with(|| manifests.runs_later(of.file)),
            };
            match runs {
                Runner::Surefire => drop(units.insert(class)),
                Runner::Failsafe => drop(later.insert(class)),
                Runner::Nobody => told.left.push(key),
            }
        }
    }
    if !told.left.is_empty() {
        told.because = Some(
            "Maven leaves a class called IT*, *IT or *ITCase to Failsafe, and no pom.xml in the tree says that it runs them",
        );
    }
    if build.is_everything {
        let phase = if later.is_empty() { "test" } else { "verify" };
        told.commands.push(start(phase));
        return told;
    }
    // A module that has none of them would end the build. Without the quotes PowerShell splits
    // the one at its dot, and cannot read the other for its commas.
    let may_be_none = "\"-Dsurefire.failIfNoSpecifiedTests=false\"";
    let run = format!("{} {may_be_none} \"-Dtest=", start("test"));
    told.commands = in_parts((&run, "\""), ",", units.into_iter());
    // Surefire is on the way there, and runs all that it has unless it is given a name. The
    // option of Failsafe has another name since 3.0.0-M8.
    let run = format!(
        "{} {may_be_none} \"-Dtest=NoUnitTest\" \"-Dfailsafe.failIfNoSpecifiedTests=false\" \"-Dit.failIfNoSpecifiedTests=false\" \"-Dit.test=",
        start("verify")
    );
    let later = in_parts((&run, "\""), ",", later.into_iter());
    told.commands.extend(later);
    told
}

/// Where Gradle has a test.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Project {
    /// The one that the build is started in.
    Root,
    /// By the path that the settings give it.
    Named(String),
    /// By its directory, where they do not say it in so many words.
    At(String),
}

pub(super) fn gradle<'a>(manifests: &Manifests, dir: &str, build: &Build<'a>) -> Told<'a> {
    let start = |dir: &str| match dir {
        "" => "./gradlew".to_string(),
        dir => format!("./gradlew -p {}", quoted(dir)),
    };
    let settings = SETTINGS.iter().find_map(|name| manifests.text(dir, name));
    let settings = without_comments(settings.as_deref().unwrap_or(""));
    let included = included(&settings);
    let mut told = Told::default();
    let mut projects: BTreeMap<Project, BTreeMap<String, BTreeSet<&str>>> = BTreeMap::new();
    for of in &build.files {
        let (project, at) = manifests.gradle_project(dir, of.file, &included);
        let Some(task) = manifests.gradle_task(&at, dir, of.file) else {
            told.left.extend(&of.names);
            told.because = Some(
                "no build file of Gradle has a task by the name of the directory below src that they are in",
            );
            continue;
        };
        let classes = of.names.iter().map(|key| manifests.index.outer_class(key));
        let tasks = projects.entry(project).or_default();
        tasks.entry(task).or_default().extend(classes);
    }
    if build.is_everything {
        let others = projects.values().flat_map(BTreeMap::keys);
        let others: BTreeSet<&String> = others.filter(|task| *task != "test").collect();
        let others: String = others
            .iter()
            .map(|task| format!(" {}", quoted(task)))
            .collect();
        told.commands.push(format!("{} test{others}", start(dir)));
        return told;
    }
    // Every task is told its own: one that is given a name and has no such test ends the build.
    let mut together = Vec::new();
    let mut apart = Vec::new();
    for (project, tasks) in projects {
        let told_so = tasks.into_iter().flat_map(|(task, classes)| {
            let task = match &project {
                Project::Named(path) => format!(":{path}:{task}"),
                Project::Root if settings.contains("include") => format!(":{task}"),
                _ => task,
            };
            let names = classes.into_iter().map(|class| format!("--tests {class}"));
            in_parts((&format!("{} ", quoted(&task)), ""), " ", names)
        });
        match &project {
            Project::At(at) => {
                let start = format!("{} ", start(at));
                apart.extend(in_parts((&start, ""), " ", told_so));
            }
            _ => together.extend(told_so),
        }
    }
    let start = format!("{} ", start(dir));
    told.commands = in_parts((&start, ""), " ", together.into_iter());
    told.commands.extend(apart);
    told
}

/// The paths of the projects that the settings of Gradle include by a name in quotes, and of
/// those around them. None when one of them may be in another directory than its path says.
pub(crate) fn included(settings: &str) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    if settings.contains("projectDir") {
        return paths;
    }
    for list in settings.split("include").skip(1) {
        let mut rest = list;
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_whitespace() || "(,".contains(c));
            let Some(quote) = rest.chars().next().filter(|c| "\"'".contains(*c)) else {
                break;
            };
            let Some((path, after)) = rest[1..].split_once(quote) else {
                break;
            };
            let path = path.trim_start_matches(':');
            let around = path
                .match_indices(':')
                .map(|(at, _)| path[..at].to_string());
            paths.extend(around);
            paths.insert(path.to_string());
            rest = after;
        }
    }
    paths
}

/// The text of a build file of Gradle without its comments. What looks like one in quotes is
/// none: `"https://a"` and `"**/*.class"`.
pub(crate) fn without_comments(text: &str) -> String {
    let mut left = String::new();
    let mut quote = None;
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        let after = rest.as_str();
        match (quote, c) {
            // One that is not closed on its line is no quote.
            (_, '\n') => quote = None,
            (Some(open), c) if c == open => quote = None,
            (Some(_), '\\') => {
                left.push(c);
                left.extend(rest.next());
                continue;
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '/') if after.starts_with('/') => {
                let end = after.find('\n').unwrap_or(after.len());
                rest = after[end..].chars();
                continue;
            }
            (None, '/') if after.starts_with('*') => {
                let end = after[1..].find("*/").map_or(after.len(), |end| end + 3);
                rest = after[end..].chars();
                left.push(' ');
                continue;
            }
            _ => {}
        }
        left.push(c);
    }
    left
}

/// A path in a directory, where the root is "".
pub(crate) fn joined(dir: &str, path: &str) -> String {
    match (dir, path) {
        ("", path) => path.to_string(),
        (dir, "") => dir.to_string(),
        (dir, path) => format!("{dir}/{path}"),
    }
}

impl Manifests<'_> {
    /// The project of a file in the build that is started in `dir`, and the directory of it.
    fn gradle_project(
        &self,
        dir: &str,
        file: &str,
        included: &BTreeSet<String>,
    ) -> (Project, String) {
        let above = |of: &str| of.rsplit_once('/').map(|(above, _)| above.to_string());
        let mut inside = above(below(dir, file));
        while let Some(path) = inside {
            let at = joined(dir, &path);
            let named = path.replace('/', ":");
            if included.contains(&named) {
                return (Project::Named(named), at);
            }
            if BUILDS.iter().any(|name| self.text(&at, name).is_some()) {
                return (Project::At(at.clone()), at);
            }
            inside = above(&path);
        }
        (Project::Root, dir.to_string())
    }

    /// The task that runs a file of the project in `at`: `test` for `src/test`, and for any other
    /// source set the one of its name, which is what Gradle's own plugin calls it. None where no
    /// build file has that name.
    fn gradle_task(&self, at: &str, dir: &str, file: &str) -> Option<String> {
        let mut parts = below(at, file).split('/');
        let set = match (parts.next(), parts.next(), parts.next()) {
            (Some("src"), Some(set), Some(_)) => set,
            _ => return Some("test".to_string()),
        };
        // A module that is there for its tests can have them in `main`.
        if matches!(set, "test" | "main") {
            return Some("test".to_string());
        }
        let is_in_name = |c: char| is_letter(c) || c == '_';
        let is_named = |text: &str| {
            let text = without_comments(text);
            let mut words = text.split(|c: char| !is_in_name(c));
            words.any(|word| word == set)
        };
        let around = self.above(file, &BUILDS);
        let of_build = around.take_while(|of| of.len() >= dir.len());
        let mut texts = of_build.flat_map(|of| BUILDS.map(|name| self.text(of, name)));
        let is_one = set.chars().all(is_in_name)
            && texts.any(|text| text.is_some_and(|text| is_named(&text)));
        is_one.then(|| set.to_string())
    }

    /// A `pom.xml`, each read once: many have the same parent.
    fn pom(&self, path: &str) -> Option<Rc<Pom>> {
        let mut known = self.poms.borrow_mut();
        let read = |path: &String| {
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            let text = without(&self.text(dir, name)?, "<!--", "-->");
            let text: String = text.split_whitespace().collect();
            Some(Rc::new(Pom {
                path: path.clone(),
                name: own_name(&text),
                text,
            }))
        };
        let pom = known.entry(path.to_string());
        pom.or_insert_with_key(read).clone()
    }

    /// The `pom.xml` that a file is built by and those that it inherits from. The last is
    /// whether there is one more that is not in the tree.
    pub(crate) fn poms_of(&self, file: &str) -> (Vec<Rc<Pom>>, bool) {
        let mut poms: Vec<Rc<Pom>> = Vec::new();
        let nearest = self.above(file, &["pom.xml"]).next();
        let mut next = nearest.map(|dir| joined(dir, "pom.xml"));
        let mut wanted: Option<String> = None;
        while let Some(path) = next.take() {
            let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
            let pom = self.pom(&path).filter(|_| poms.len() < MOST_PARENTS);
            let Some(pom) = pom else {
                return (poms, true);
            };
            // Maven looks at who it is as well, and takes the one that was published.
            if wanted.is_some_and(|wanted| pom.name.as_ref() != Some(&wanted)) {
                return (poms, true);
            }
            let parent = between(&pom.text, "<parent>", "</parent>").map(str::to_string);
            poms.push(pom);
            let Some(parent) = parent else {
                return (poms, false);
            };
            wanted = between(&parent, "<artifactId>", "</artifactId>").map(str::to_string);
            let at = match between(&parent, "<relativePath>", "</relativePath>") {
                Some(at) => at,
                None if parent.contains("<relativePath") => "",
                None => "..",
            };
            next = (!at.is_empty()).then(|| up_from(dir, at)).flatten();
            next = next.map(|at| match at.ends_with(".xml") {
                true => at,
                false => joined(&at, "pom.xml"),
            });
            if next.is_none() {
                return (poms, true);
            }
        }
        (poms, false)
    }

    /// Who runs the integration tests of the module that a file is in.
    fn runs_later(&self, file: &str) -> Runner {
        let (poms, has_more) = self.poms_of(file);
        let blocks = |pom: &str, name: &str| -> Vec<String> {
            let artifact = format!("<artifactId>{name}</artifactId>");
            let blocks = pom.split("<plugin>").skip(1);
            let blocks = blocks.filter_map(|block| block.split("</plugin>").next());
            blocks
                .filter(|block| block.contains(&artifact))
                .map(str::to_string)
                .collect()
        };
        let mut is_bound = false;
        let mut has_goal = has_more;
        let mut is_off = false;
        let mut takes_all = false;
        for (n, pom) in poms.iter().enumerate() {
            let pom = &without(&pom.text, "<profiles>", "</profiles>");
            let own = without(pom, "<pluginManagement>", "</pluginManagement>");
            let is_passed_on =
                |block: &String| n == 0 || !block.contains("<inherited>false</inherited>");
            is_bound |= blocks(&own, "maven-failsafe-plugin")
                .iter()
                .any(is_passed_on);
            is_off |= pom.contains("<skipITs>true<");
            for block in blocks(pom, "maven-failsafe-plugin") {
                has_goal |= block.contains("<goal>integration-test</goal>");
                is_off |= ["<skip>true<", "<skipTests>true<", "<phase>none<"]
                    .iter()
                    .any(|off| block.contains(off));
            }
            let surefire = blocks(pom, "maven-surefire-plugin");
            takes_all |= surefire.iter().any(|block| block.contains("<include>"));
        }
        match (is_bound && has_goal && !is_off, takes_all) {
            (true, _) => Runner::Failsafe,
            (false, true) => Runner::Surefire,
            (false, false) => Runner::Nobody,
        }
    }
}

/// What is between two marks, the first time they are there.
fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    Some(text.split_once(open)?.1.split_once(close)?.0)
}

/// What a `pom.xml` calls itself, and not what it calls its parent or a plugin.
fn own_name(pom: &str) -> Option<String> {
    let mut own = pom.to_string();
    for part in [
        "parent",
        "profiles",
        "dependencyManagement",
        "dependencies",
        "build",
        "reporting",
    ] {
        own = without(&own, &format!("<{part}>"), &format!("</{part}>"));
    }
    between(&own, "<artifactId>", "</artifactId>").map(str::to_string)
}

/// A path that is written as seen from a directory. None when it leads out of the tree.
pub(crate) fn up_from(dir: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}
