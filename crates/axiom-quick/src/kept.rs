//! What was kept of a build: its classes, the source that each came from, and how it starts
//! the JVM of its tests.
//!
//! It is all below `.axiom/quick` and a copy. A build, an editor or another agent can write into
//! `target` at any time, and what is changed here is never seen by a build.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// What decides on what is kept and what it means. A number would have to be remembered.
const WRITTEN_BY: &str = concat!(
    include_str!("kept.rs"),
    include_str!("watched.rs"),
    include_str!("class_file.rs"),
    include_str!("java/Watch.java"),
);

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Kept {
    version: String,
    /// Where the project was. Paths in the arguments of a JVM are whole ones.
    pub root: String,
    /// The files that say how it is built, by their digests.
    pub build_files: BTreeMap<String, String>,
    /// How long the last one took.
    pub seconds: f64,
    /// By the directory that the build writes them to, such as `core/target/classes`.
    pub outputs: BTreeMap<String, Output>,
    /// How tests run, by the directory with their classes.
    pub modules: BTreeMap<String, Runs>,
    /// Tests that were asked for and that a green build did not run, by their files, with the
    /// digest of what that can be for: the text and the command.
    pub not_run: BTreeMap<String, String>,
    /// What the compiler of the build is told to refuse beside what is wrong.
    pub refuses: BTreeSet<String>,
    /// What lies beside the source of a module and is none, by its digest.
    pub data: BTreeMap<String, BTreeMap<String, String>>,
}

/// One directory of classes.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Output {
    /// The directory of the `pom.xml` that it is from.
    pub module: String,
    pub sources: BTreeMap<String, Source>,
    /// The directories that the packages start in, each with a slash at its end.
    pub roots: BTreeSet<String>,
    /// What else is in there, with the file that it is a plain copy of.
    pub copies: BTreeMap<String, Option<String>>,
    /// The directories that all is copied from as it is.
    pub copied_from: BTreeSet<String>,
    /// The options that make the same classes of the same source.
    pub flags: Option<Vec<String>>,
    /// Source that something else has changed for since it was compiled.
    pub stale: BTreeSet<String>,
    /// Something in there that is from no file of the project, so that a tool made it.
    pub made: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Source {
    /// None when it is no text.
    pub text: Option<String>,
    /// As paths in the directory.
    pub classes: BTreeSet<String>,
    /// Whether the compiler alone was seen to make these classes: they were compiled here, or
    /// they are the build's and the same came out.
    pub is_proven: bool,
}

/// The ways in which the build runs the tests of a module, such as those with a tag in a JVM of
/// another kind.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Runs {
    /// By what one differs from the next in.
    pub all: BTreeMap<String, Module>,
    /// Whether there are as many as Maven said that it has. One by a tag starts no JVM when nobody
    /// has the tag.
    pub is_whole: bool,
    /// Whether the build ended with a red test of this module, so that nothing is known of what
    /// comes after that.
    pub is_cut: bool,
    /// Tests that no run is for that was seen, by their names for JUnit. The build was asked.
    pub asked: BTreeSet<String>,
    /// Those of them that are in a class that the build ran after that. It has no run for them.
    pub for_nobody: BTreeSet<String>,
}

impl Kept {
    pub fn runs(&self) -> impl Iterator<Item = &Module> {
        self.modules.values().flat_map(|runs| runs.all.values())
    }
}

/// How the tests of a module are run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Module {
    pub jvm: Jvm,
    pub path: Vec<Entry>,
    /// What the JVM has beside the class path of the tests, such as the engine for JUnit 4. No
    /// source is compiled with it.
    pub behind: Vec<Entry>,
    /// Whether each class can have had a JVM of its own in the build.
    pub is_apart: bool,
    /// How many of them the build has side by side.
    pub forks: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum Entry {
    Output(String),
    Jar(String, Stamp),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Jvm {
    /// `platform` or `junit4`
    pub runner: String,
    pub home: String,
    pub directory: String,
    pub arguments: Vec<String>,
    pub properties: Vec<(String, String)>,
    pub environment: Vec<(String, String)>,
    /// What JUnit is told and no property says: tags, engines and parameters.
    pub settings: BTreeMap<String, String>,
}

/// The size and the time of a file, which is another one when the file is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Stamp(u64, u64);

impl Stamp {
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        let time = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(Self(meta.len(), time.as_nanos() as u64))
    }
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// The directory where one build is kept. Nobody else gets in while this is there.
pub(crate) struct Store {
    dir: PathBuf,
    _lock: File,
}

impl Store {
    /// Where all of it is.
    pub fn above(root: &Path) -> PathBuf {
        root.join(".axiom").join("quick")
    }

    pub fn open(root: &Path, build: &str) -> io::Result<Self> {
        let above = Self::above(root);
        let dir = above.join(&digest(build.as_bytes())[..16]);
        std::fs::create_dir_all(&dir)?;
        // Nobody wants these in a commit, whatever the project says of `.axiom`.
        let ignore = above.join(".gitignore");
        if !ignore.exists() {
            std::fs::write(ignore, "*\n")?;
        }
        let lock = File::create(dir.join("lock"))?;
        lock.lock()?;
        Ok(Self { dir, _lock: lock })
    }

    fn state(&self) -> PathBuf {
        self.dir.join("kept.json")
    }

    /// None when there is nothing, which goes for what is damaged or from another version too:
    /// a build can always say it again.
    pub fn load(&self, root: &str) -> Option<Kept> {
        let text = std::fs::read(self.state()).ok()?;
        let found: Kept = serde_json::from_slice(&text).ok()?;
        (found.version == digest(WRITTEN_BY.as_bytes()) && found.root == root).then_some(found)
    }

    /// From here until `save` the classes are not what `kept.json` says, so there is none.
    pub fn is_changing(&self) -> io::Result<()> {
        match std::fs::remove_file(self.state()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    pub fn save(&self, kept: &mut Kept) -> io::Result<()> {
        kept.version = digest(WRITTEN_BY.as_bytes());
        let new = self.dir.join("kept.json.new");
        std::fs::write(&new, serde_json::to_vec(kept)?)?;
        std::fs::rename(new, self.state())
    }

    /// The copy of a directory of classes.
    pub fn classes(&self, output: &str) -> PathBuf {
        self.dir
            .join("classes")
            .join(&digest(output.as_bytes())[..16])
    }
}

/// The files below a directory, by their paths from there with `/` between the parts.
pub(crate) fn files_below(dir: &Path) -> io::Result<Vec<String>> {
    fn walk(dir: &Path, before: &str, found: &mut Vec<String>) -> io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = format!("{before}{}", name.to_string_lossy());
            if entry.file_type()?.is_dir() {
                walk(&entry.path(), &format!("{name}/"), found)?;
            } else {
                found.push(name);
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(dir, "", &mut found)?;
    Ok(found)
}
