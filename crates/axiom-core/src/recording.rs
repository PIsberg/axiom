//! What each test ran when all of them ran once.
//!
//! A graph of the code says what a test could run. In Java that is often everything: the
//! median symbol of the main module of async-test-lib leads to 98.5% of its tests. What a test
//! did run is far less, and `axiom record` writes it down. It can leave a test out for one kind
//! of change only, which is another body for a method that was there: whoever did not run it
//! cannot tell. Everything else is for the graph. The other way round it adds the tests that ran or read what changed and to which
//! nothing in the graph leads, by reflection or by a path.
//!
//! What a test is charged with is what its process ran, and every process that this one
//! started, because a value that one test made can be what the next one finds.

use crate::git::{folded, git};
use axiom_ast::AstIndex;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Processes, by their numbers.
type Processes = BTreeSet<u32>;
/// The first and the last line, counted from one.
type Lines = (usize, usize);

#[derive(Debug, Serialize, Deserialize)]
pub struct Recording {
    /// The commit whose files ran.
    pub at: String,
    pub command: String,
    pub processes: usize,
    /// Those that ended without saying what they ran.
    unknown: Processes,
    /// The tests that were seen running, with the set of processes each is charged with.
    tests: BTreeMap<String, usize>,
    /// What ran in each file: the lines of a method, or none for all of the file, and who
    /// ran it.
    files: BTreeMap<String, Vec<(Vec<Lines>, usize)>>,
    /// Who opened which file of the project, or listed which directory.
    read: BTreeMap<String, usize>,
    sets: Vec<Processes>,
}

/// A method that has another body: its symbol, its file and where it was in that.
pub struct Body<'a> {
    pub key: String,
    pub file: &'a str,
    pub lines: Vec<Lines>,
}

/// A process and those that it was started by, each as its number and when it began.
type Chain = Vec<(u32, i64)>;

impl Recording {
    fn path(root: &Path) -> PathBuf {
        root.join(".axiom").join("ran.json")
    }

    /// Why nobody should go by the recording that is there. One that is in git came with the
    /// code, and whoever sends a change could have sent it, to say that no test runs that.
    pub fn is_not_ours(root: &Path) -> Result<Option<String>, String> {
        for path in [root.join(".axiom"), Self::path(root)] {
            match std::fs::symlink_metadata(&path) {
                Ok(there) if there.is_symlink() => {
                    return Ok(Some(format!("{} is a link", path.display())));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(format!("{} cannot be read: {e}", path.display())),
            }
        }
        // A disk that does not tell letters apart gives it by any spelling, and a submodule
        // has no files here, only itself. Windows also gives a long name a short one, such as
        // AXIOM~1, so whatever is as deep is asked for where it leads.
        let listed = git(root, &["ls-files", "-z"])?;
        let real = |path: PathBuf| std::fs::canonicalize(path).ok();
        let (directory, file) = (real(root.join(".axiom")), real(Self::path(root)));
        let is_it = |name: &&str| {
            let there = match name.split('/').count() {
                1 => &directory,
                2 => &file,
                _ => return false,
            };
            matches!(&*folded(name), ".axiom" | ".axiom/ran.json")
                || (there.is_some() && real(root.join(name)) == *there)
        };
        let found = listed
            .split('\0')
            .filter(|name| !name.is_empty())
            .find(is_it);
        Ok(found.map(|name| {
            let other = match name {
                ".axiom/ran.json" => String::new(),
                name => format!(" as {}", name.escape_debug()),
            };
            format!(".axiom/ran.json is in git{other}, so it can say what whoever sent it wants")
        }))
    }

    /// The last recording of a project, if there is one.
    pub fn load(root: &Path) -> Result<Option<Self>, String> {
        let path = Self::path(root);
        let text = match std::fs::read(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{} cannot be read: {e}", path.display())),
        };
        let damaged = || {
            format!(
                "{} is damaged. Remove it, or run axiom record again",
                path.display()
            )
        };
        let found: Self = serde_json::from_slice(&text).map_err(|_| damaged())?;
        let of_files = found.files.values().flatten().map(|(_, set)| set);
        let is_whole = found
            .tests
            .values()
            .chain(of_files)
            .chain(found.read.values())
            .all(|set| *set < found.sets.len());
        // It is handed to git.
        let is_commit = found.at.len() >= 40 && found.at.bytes().all(|b| b.is_ascii_hexdigit());
        (is_whole && is_commit)
            .then_some(Some(found))
            .ok_or_else(damaged)
    }

    /// Puts it where `load` looks, and says where that is.
    pub fn save(&self, root: &Path) -> std::io::Result<PathBuf> {
        let path = Self::path(root);
        std::fs::create_dir_all(root.join(".axiom"))?;
        let new = path.with_extension("json.new");
        // Not through a link that has this name.
        match std::fs::remove_file(&new) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        std::fs::File::create_new(&new)?.write_all(&serde_json::to_vec(self)?)?;
        std::fs::rename(&new, &path)?;
        Ok(path)
    }

    /// How many tests it knows, and how many groups of them it can tell apart.
    pub fn size(&self) -> (usize, usize) {
        let groups: BTreeSet<&usize> = self.tests.values().collect();
        (self.tests.len(), groups.len())
    }

    /// The packages that a project has, as a class file writes them.
    pub fn packages(index: &AstIndex) -> BTreeSet<String> {
        let files = index.files().into_iter().filter(|file| is_jvm(file));
        let of_file = |file: String| {
            // The key of a type in a type has that in front of it, and not only the package.
            let keys = index.symbols_of_file(&file);
            let owners = keys.iter().map(|key| key.split("::").next().unwrap_or(""));
            let outer = owners.min_by_key(|owner| owner.matches('.').count())?;
            let package = outer.rsplit_once('.').map_or("", |(package, _)| package);
            Some(package.replace('.', "/"))
        };
        files.filter_map(of_file).collect()
    }

    /// Puts together what the processes below `us` wrote into a directory.
    pub fn of(
        records: &Path,
        us: u32,
        index: &AstIndex,
        root: &Path,
        at: &str,
        command: &str,
    ) -> Result<Self, String> {
        let mut found = Self {
            at: at.to_string(),
            command: command.to_string(),
            processes: 0,
            unknown: Processes::new(),
            tests: BTreeMap::new(),
            files: BTreeMap::new(),
            read: BTreeMap::new(),
            sets: Vec::new(),
        };
        let listed = git(root, &["ls-files", "-z"])?;
        let mut tracked: BTreeSet<&str> = BTreeSet::new();
        for file in listed.split('\0') {
            let mut path = Some(file);
            while let Some(one) = path.filter(|one| tracked.insert(one)) {
                path = one.rsplit_once('/').map(|(directory, _)| directory);
            }
        }
        let mut chains: Vec<Chain> = Vec::new();
        let mut ran: HashMap<String, Processes> = HashMap::new();
        let unreadable = |e: std::io::Error| format!("what was recorded cannot be read: {e}");
        for entry in std::fs::read_dir(records).map_err(unreadable)? {
            let began = entry.map_err(unreadable)?.path();
            if began.extension().is_none_or(|ext| ext != "began") {
                continue;
            }
            let number = chains.len() as u32;
            chains.push(chain(&std::fs::read_to_string(&began).map_err(unreadable)?));
            let said = std::fs::read_to_string(began.with_extension("ran")).unwrap_or_default();
            let Some(said) = said.trim_end().strip_suffix("end") else {
                found.unknown.insert(number);
                continue;
            };
            for line in said.lines() {
                if let Some(who) = ran.get_mut(line) {
                    who.insert(number);
                } else {
                    ran.insert(line.to_string(), Processes::from([number]));
                }
            }
        }
        found.processes = chains.len();

        let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
        for file in index.files().into_iter().filter(|file| is_jvm(file)) {
            let name = file.rsplit('/').next().unwrap_or(&file).to_string();
            by_name.entry(name).or_default().push(file);
        }
        let mut numbers: HashMap<Processes, usize> = HashMap::new();
        let mut set_of = |sets: &mut Vec<Processes>, who: Processes| {
            *numbers.entry(who).or_insert_with_key(|who| {
                sets.push(who.clone());
                sets.len() - 1
            })
        };
        let mut ran: Vec<(String, Processes)> = ran.into_iter().collect();
        ran.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let of_line = |line: &str| {
            let mut parts = line.split('\t').map(str::to_string);
            [(); 4].map(|()| parts.next().unwrap_or_default())
        };
        // One that was only read does not say what it was compiled from.
        let loaded = ran.iter().map(|(line, _)| of_line(line));
        let source_of: HashMap<String, String> = loaded
            .filter(|[_, _, source, _]| !source.is_empty() && source != "?")
            .map(|[_, class, source, _]| (class, source))
            .collect();
        for (line, who) in ran {
            let [mut from, mut class, mut source, lines] = of_line(&line);
            if from == "read" {
                let Some(name) = class.strip_suffix(".class") else {
                    if tracked.contains(class.as_str()) {
                        let set = set_of(&mut found.sets, who);
                        found.read.insert(class, set);
                    }
                    continue;
                };
                let mut last = name.rsplitn(3, '/');
                let (name, package) = (last.next().unwrap_or(""), last.next().unwrap_or(""));
                (from, class) = (class.clone(), format!("{package}/{name}"));
            } else if source.is_empty() {
                source = source_of.get(&class).cloned().unwrap_or_default();
            }
            if source == "?" {
                found.unknown.extend(who);
                continue;
            }
            let set = set_of(&mut found.sets, who);
            for file in files_of(&by_name, &from, &class, &source) {
                let methods = found.files.entry(file.clone()).or_default();
                methods.push((ranges(&lines), set));
            }
        }

        for methods in found.files.values_mut() {
            methods.sort();
            methods.dedup();
        }

        // What a process started, however far down, is a part of it. One that nobody here
        // started can belong to anybody.
        let mut charged: Vec<Processes> = (0..chains.len() as u32).map(|n| [n].into()).collect();
        let mut of_all = Processes::new();
        let mut by_id: HashMap<u32, Vec<usize>> = HashMap::new();
        for (n, chain) in chains.iter().enumerate() {
            by_id.entry(chain[0].0).or_default().push(n);
        }
        for (n, chain) in chains.iter().enumerate() {
            for (id, began) in &chain[1..] {
                for above in by_id.get(id).into_iter().flatten() {
                    // The clock of one process can be a second off that of another.
                    if (chains[*above][0].1 - began).abs() <= 2_000 {
                        charged[*above].insert(n as u32);
                    }
                }
            }
            if !chain[1..].iter().any(|(id, _)| *id == us) {
                of_all.insert(n as u32);
            }
        }

        let tests: BTreeSet<String> = index.test_symbol_paths().into_iter().collect();
        let of_files: Vec<(String, BTreeSet<&str>)> = index.by_file(&tests).into_iter().collect();
        let seen = of_files.par_iter().filter_map(|(file, tests)| {
            let methods = found.files.get(file)?;
            let text = std::fs::read_to_string(root.join(file)).ok()?;
            let mut seen: Vec<(String, Processes)> = Vec::new();
            for (key, lines) in AstIndex::declared_in(file, &text) {
                if !tests.contains(key.as_str()) {
                    continue;
                }
                let own = methods
                    .iter()
                    .filter(|(of_method, _)| overlap(of_method, &[lines]));
                let who: Processes = own
                    .flat_map(|(_, set)| &found.sets[*set])
                    .copied()
                    .collect();
                if !who.is_empty() {
                    seen.push((key, who));
                }
            }
            Some(seen)
        });
        let seen: Vec<Vec<(String, Processes)>> = seen.collect();
        let mut of_test: BTreeMap<String, Processes> = BTreeMap::new();
        for (key, who) in seen.into_iter().flatten() {
            of_test.entry(key).or_default().extend(who);
        }
        for (key, who) in of_test {
            let with_theirs = who.iter().flat_map(|n| &charged[*n as usize]);
            let all = with_theirs.chain(&of_all).copied().collect();
            let set = set_of(&mut found.sets, all);
            found.tests.insert(key, set);
        }
        Ok(found)
    }

    /// Takes out what is in the files of these classes, or says which has none.
    pub fn forget(&mut self, index: &AstIndex, classes: &BTreeSet<String>) -> Result<(), String> {
        let files = index.files();
        for class in classes {
            let path = format!("/{}", class.replace('.', "/"));
            let name = path.rsplit('/').next().unwrap_or("");
            let named = |file: &&String| {
                let stem = file.rsplit_once('.').map_or("", |(stem, _)| stem);
                is_jvm(file) && stem.rsplit('/').next() == Some(name)
            };
            let named: Vec<&String> = files.iter().filter(named).collect();
            // Only in Java is the package always the directory.
            let is_there = |file: &&&String| {
                let stem = file.rsplit_once('.').map_or("", |(stem, _)| stem);
                format!("/{stem}").ends_with(&path)
            };
            let exact: Vec<&String> = named.iter().filter(is_there).copied().collect();
            let of_class = if exact.is_empty() { named } else { exact };
            if of_class.is_empty() {
                return Err(class.clone());
            }
            for key in of_class
                .into_iter()
                .flat_map(|file| index.symbols_of_file(file))
            {
                self.tests.remove(&key);
            }
        }
        Ok(())
    }

    /// The processes that ran one of these bodies or read one of these files, by the lines
    /// and the paths from when it was recorded. With a file goes whether it came or went,
    /// which whoever listed its directory can tell.
    fn that_met(&self, bodies: &[Body], files: &[(&str, bool)]) -> Processes {
        let mut who = Processes::new();
        for body in bodies {
            for (of_method, set) in self.files.get(body.file).into_iter().flatten() {
                if of_method.is_empty() || overlap(of_method, &body.lines) {
                    who.extend(&self.sets[*set]);
                }
            }
        }
        for (file, came_or_went) in files {
            let directory = file.rsplit_once('/').map_or("", |(directory, _)| directory);
            let listed = came_or_went.then(|| self.read.get(directory)).flatten();
            for set in self.read.get(*file).into_iter().chain(listed) {
                who.extend(&self.sets[*set]);
            }
        }
        who
    }

    fn sets_with(&self, who: &Processes) -> Vec<bool> {
        self.sets.iter().map(|set| !set.is_disjoint(who)).collect()
    }

    /// The tests that such a change can make fail for all that is known: those that met it
    /// and those of which nobody saw all.
    pub fn in_question<'a>(
        &self,
        bodies: &[Body],
        files: &[(&str, bool)],
        tests: impl Iterator<Item = &'a String>,
    ) -> BTreeSet<String> {
        let mut who = self.that_met(bodies, files);
        who.extend(&self.unknown);
        let is_hit = self.sets_with(&who);
        tests
            .filter(|test| self.tests.get(*test).is_none_or(|set| is_hit[*set]))
            .cloned()
            .collect()
    }

    /// The tests that were seen meeting it.
    pub fn seen_with(&self, bodies: &[Body], files: &[(&str, bool)]) -> BTreeSet<String> {
        let is_hit = self.sets_with(&self.that_met(bodies, files));
        let seen = self.tests.iter().filter(|(_, set)| is_hit[**set]);
        seen.map(|(test, _)| test.clone()).collect()
    }

    /// Whether any process opened a file.
    pub fn was_read(&self, file: &str) -> bool {
        self.read.contains_key(file)
    }
}

fn is_jvm(file: &str) -> bool {
    let ext = file.rsplit('.').next().unwrap_or("");
    matches!(ext, "java" | "kt" | "scala")
}

fn chain(text: &str) -> Chain {
    let one = |part: &str| {
        let (id, began) = part.split_once('@').unwrap_or((part, ""));
        (id.parse().unwrap_or(0), began.parse().unwrap_or(0))
    };
    let chain: Chain = text.split_whitespace().map(one).collect();
    if chain.is_empty() {
        vec![(0, 0)]
    } else {
        chain
    }
}

/// `3-5,9` as ranges.
fn ranges(text: &str) -> Vec<Lines> {
    let parts = text.split(',').filter(|part| !part.is_empty());
    let one = |part: &str| {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        Some((first.parse().ok()?, last.parse().ok()?))
    };
    parts.filter_map(one).collect()
}

fn overlap(these: &[Lines], those: &[Lines]) -> bool {
    let mut pairs = these.iter().flat_map(|a| those.iter().map(move |b| (a, b)));
    pairs.any(|(a, b)| a.0 <= b.1 && b.0 <= a.1)
}

/// The files that a class can be from. `from` is where it was loaded, as
/// `core/target/classes`, and says which module when several have such a file.
fn files_of<'a>(
    by_name: &'a HashMap<String, Vec<String>>,
    from: &str,
    class: &str,
    source: &str,
) -> Vec<&'a String> {
    let (package, name) = class.rsplit_once('/').unwrap_or(("", class));
    let outer = format!("{}.java", name.split('$').next().unwrap_or(name));
    let source = if source.is_empty() { &outer } else { source };
    let Some(all) = by_name.get(source) else {
        return Vec::new();
    };
    let mut found: Vec<&String> = all
        .iter()
        .filter(|file| {
            let directory = file.rsplit_once('/').map_or("", |(directory, _)| directory);
            format!("/{directory}").ends_with(&format!("/{package}"))
        })
        .collect();
    // Only in Java is the package always the directory.
    if found.is_empty() && !source.ends_with(".java") {
        found = all.iter().collect();
    }
    let parts: Vec<&str> = from.split('/').collect();
    let built = parts
        .iter()
        .rposition(|part| matches!(*part, "target" | "build" | "out" | "bin"));
    if let Some(built) = built {
        let module: String = parts[..built]
            .iter()
            .map(|part| format!("{part}/"))
            .collect();
        let is_there = |file: &&&String| file.starts_with(&module);
        if found.iter().any(|file| is_there(&file)) {
            found.retain(|file| is_there(&file));
        }
    }
    found
}
