//! The files of the project, and which module of Maven each is a part of.

use crate::kept::{Kept, digest};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

pub(crate) struct Tree<'a> {
    pub root: &'a Path,
    files: &'a BTreeSet<String>,
    /// The directories with a `pom.xml`, where the root is "".
    poms: BTreeSet<&'a str>,
}

/// What is compiled into classes.
pub(crate) fn is_source(path: &str) -> bool {
    [".java", ".kt", ".scala", ".groovy"]
        .iter()
        .any(|end| path.ends_with(end))
}

impl<'a> Tree<'a> {
    pub fn of(root: &'a Path, files: &'a BTreeSet<String>) -> Self {
        let directory = |path: &'a String| match path.strip_suffix("pom.xml")? {
            "" => Some(""),
            dir => dir.strip_suffix('/'),
        };
        let poms = files.iter().filter_map(directory).collect();
        Self { root, files, poms }
    }

    /// The directory of the `pom.xml` that a path is below of, the nearest one.
    pub fn module_of(&self, path: &str) -> Option<&'a str> {
        let mut rest = path;
        loop {
            rest = rest.rsplit_once('/').map_or("", |(above, _)| above);
            if let Some(dir) = self.poms.get(rest) {
                return Some(dir);
            }
            if rest.is_empty() {
                return None;
            }
        }
    }

    /// The files below a directory, which ends in a slash or is "", that belong to a module.
    pub fn below(&self, directory: &str, module: &str) -> impl Iterator<Item = &'a String> {
        let start = directory.to_string();
        let from = self.files.range(start.clone()..);
        from.take_while(move |path| path.starts_with(&start))
            .filter(move |path| self.module_of(path) == Some(module))
    }

    /// By the name of the file without its directory.
    pub fn by_name(&self) -> HashMap<&'a str, Vec<&'a str>> {
        let mut found: HashMap<&str, Vec<&str>> = HashMap::new();
        for path in self.files {
            let name = path.rsplit('/').next().unwrap_or(path);
            found.entry(name).or_default().push(path);
        }
        found
    }

    /// The bytes of these, without those that are not there.
    pub fn read<'b>(&self, paths: impl Iterator<Item = &'b String>) -> BTreeMap<String, Vec<u8>> {
        let paths: Vec<&String> = paths.collect();
        let read = |path: &&String| {
            let bytes = std::fs::read(self.root.join(path)).ok()?;
            Some((path.to_string(), bytes))
        };
        paths.par_iter().filter_map(read).collect()
    }

    pub fn digests<'b>(&self, paths: impl Iterator<Item = &'b String>) -> BTreeMap<String, String> {
        let read = self.read(paths).into_par_iter();
        read.map(|(path, bytes)| (path, digest(&bytes))).collect()
    }

    /// All that says how something in here is built. A parent can be anywhere in the tree.
    pub fn build_files(&self) -> BTreeMap<String, String> {
        let is_one = |path: &&String| {
            path.as_str() == "pom.xml"
                || path.ends_with("/pom.xml")
                || path.starts_with(".mvn/")
                || path.contains("/.mvn/")
        };
        self.digests(self.files.iter().filter(is_one))
    }

    /// How many times Maven said that it runs the tests of a module, and 0 when it did not say.
    pub fn runs_of(&self, module: &str, output: &str) -> usize {
        let pom = match module {
            "" => "pom.xml".to_string(),
            module => format!("{module}/pom.xml"),
        };
        let text = self.read([&pom].into_iter()).remove(&pom);
        let text = String::from_utf8_lossy(&text.unwrap_or_default()).into_owned();
        // The first name that is not that of the parent.
        let own = text.split_once("</parent>").map_or(&*text, |(_, own)| own);
        let name = own.split_once("<artifactId>").map_or("", |(_, rest)| rest);
        let name = name.split('<').next().unwrap_or("").trim();
        // `[INFO] --- surefire:3.7.0:test (default-test) @ core ---`
        let is_run = |line: &&str| {
            line.contains("--- ")
                && line.contains("surefire")
                && line.contains(":test (")
                && line.contains(&format!("@ {name} ---"))
        };
        output.lines().filter(is_run).count()
    }

    /// What the compiler is told to refuse that is no error in Java. It is read and not evaluated:
    /// a profile that is not active counts too.
    pub fn refusals(&self, kept: &Kept) -> BTreeSet<String> {
        let modules = kept.outputs.values().map(|output| output.module.as_str());
        let above = |module: &'a str| {
            let all = module.match_indices('/').map(|(at, _)| &module[..at]);
            all.chain([module]).map(|dir| format!("{dir}/pom.xml"))
        };
        let modules: Vec<&'a str> = self
            .files
            .iter()
            .map(String::as_str)
            .filter_map(|file| {
                let dir = file.strip_suffix("/pom.xml")?;
                modules.clone().any(|one| one == dir).then_some(dir)
            })
            .collect();
        let files: BTreeSet<String> = modules.into_iter().flat_map(above).collect();
        let files = files.into_iter().chain(["pom.xml".to_string()]);
        let files: Vec<String> = files.filter(|file| self.files.contains(file)).collect();
        let mut found = BTreeSet::new();
        for bytes in self.read(files.iter()).into_values() {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let code = text.split("<!--").enumerate().map(|(n, part)| match n {
                0 => part,
                _ => part.split_once("-->").map_or("", |(_, rest)| rest),
            });
            let code: String = code.collect();
            let is_end = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | ',');
            for word in code.split(is_end) {
                if word == "-Werror" || word.starts_with("-Xplugin:") {
                    found.insert(word.to_string());
                }
            }
            if code.contains("failOnWarning>true") {
                found.insert("-Werror".to_string());
            }
        }
        found
    }

    pub fn sources(&self) -> BTreeMap<String, Vec<u8>> {
        self.read(self.files.iter().filter(|path| is_source(path)))
    }

    /// By the module, what lies beside the source and can go into what is built of it, or did.
    pub fn data_of(&self, kept: &Kept) -> BTreeMap<String, BTreeMap<String, String>> {
        let sources = kept
            .outputs
            .values()
            .flat_map(|output| output.sources.keys());
        let sources: BTreeSet<&str> = sources.map(String::as_str).collect();
        let modules: BTreeSet<&String> =
            kept.outputs.values().map(|output| &output.module).collect();
        let digests = |module: &String| {
            let here = kept
                .outputs
                .values()
                .filter(|output| output.module == *module);
            let copied = here.flat_map(|output| output.copies.values().flatten());
            let all: BTreeSet<&String> = self
                .data(module, &sources)
                .into_iter()
                .chain(copied)
                .collect();
            (module.clone(), self.digests(all.into_iter()))
        };
        modules.into_iter().map(digests).collect()
    }

    fn data(&self, module: &str, sources: &BTreeSet<&str>) -> Vec<&'a String> {
        let start = match module {
            "" => "src/".to_string(),
            module => format!("{module}/src/"),
        };
        let is_data = |path: &&String| !path.ends_with(".java") && !sources.contains(path.as_str());
        self.below(&start, module).filter(is_data).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kept::Output;

    /// A project of these files, and what is kept of it when it has classes in these modules.
    fn with<T>(files: &[(&str, &str)], modules: &[&str], see: impl Fn(&Tree, &Kept) -> T) -> T {
        let root = tempfile::tempdir().expect("a directory");
        for (path, text) in files {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
            std::fs::write(path, text).expect("a file");
        }
        let names = files.iter().map(|(path, _)| path.to_string()).collect();
        let mut kept = Kept::default();
        for module in modules {
            let output = Output {
                module: module.to_string(),
                ..Output::default()
            };
            kept.outputs
                .insert(format!("{module}/target/classes"), output);
        }
        see(&Tree::of(root.path(), &names), &kept)
    }

    #[test]
    fn what_the_compiler_refuses_is_read_from_the_module_and_above() {
        let files = [
            (
                "pom.xml",
                "<arg>-Werror</arg><!-- <arg>-Xplugin:No</arg> -->",
            ),
            ("a/pom.xml", "<arg>-Xplugin:ErrorProne -Xep:A:ERROR</arg>"),
            ("a/b/pom.xml", "<artifactId>b</artifactId>"),
            ("strict/pom.xml", "<failOnWarning>true</failOnWarning>"),
            ("other/pom.xml", "<arg>-Xplugin:Other</arg>"),
        ];
        let found = with(&files, &["a/b"], |tree, kept| tree.refusals(kept));
        let found: Vec<&str> = found.iter().map(String::as_str).collect();
        assert_eq!(found, ["-Werror", "-Xplugin:ErrorProne"]);
        let found = with(&files, &["other"], |tree, kept| tree.refusals(kept));
        assert_eq!(found.len(), 2, "{found:?}");
        let alone = with(&files[3..4], &["strict"], |tree, kept| tree.refusals(kept));
        assert!(alone.contains("-Werror"), "{alone:?}");
    }

    #[test]
    fn how_often_the_tests_of_a_module_run_is_said_by_maven() {
        let own = "<parent><artifactId>all</artifactId></parent><artifactId>core</artifactId>";
        let files = [
            ("pom.xml", "<artifactId>all</artifactId>"),
            ("core/pom.xml", own),
        ];
        let output = "[INFO] --- surefire:3.7.0:test (default-test) @ core ---
[INFO] --- maven-surefire-plugin:2.22.2:test (alone) @ core ---
[INFO] --- compiler:3.16.0:testCompile (default-testCompile) @ core ---
[INFO] --- surefire:3.7.0:test (default-test) @ core-more ---
";
        let of = |module: &str| with(&files, &[], |tree, _| tree.runs_of(module, output));
        assert_eq!((of("core"), of("")), (2, 0));
    }
}
