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
            path.as_str() == "pom.xml" || path.ends_with("/pom.xml") || path.starts_with(".mvn/")
        };
        self.digests(self.files.iter().filter(is_one))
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
