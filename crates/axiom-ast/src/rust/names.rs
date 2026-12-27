//! What the names in Rust files mean, once every file is read.
//!
//! Packages and modules first, then what each `impl` is for, and then each mention: by its
//! path, or by the type of the value a method is called on.

use super::*;
use crate::AstIndex;
use crate::sources::{above, beside};
use rayon::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// A package, by what its `Cargo.toml` says.
#[derive(Default)]
struct Package {
    name: String,
    /// The name and the file of its library, where they are not the usual ones.
    library: (Option<String>, Option<String>),
    programs: Vec<(Option<String>, Option<String>)>,
    /// What it depends on, by the name that is given to it here.
    needs: HashMap<String, String>,
}

impl Package {
    /// Read the few lines that matter. Nothing here has to be right about all of TOML.
    fn of(text: &str) -> Option<Self> {
        let mut package = Self::default();
        let mut section = String::new();
        let quoted = |value: &str| {
            let value = value.trim().split('"').nth(1)?;
            (value.len() <= AstIndex::LONGEST_NAME).then(|| value.to_string())
        };
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line.trim_matches(['[', ']', ' ']).to_string();
                if line.starts_with("[[bin]]") {
                    package.programs.push((None, None));
                }
                let name = section.rsplit_once("dependencies.").map(|(_, name)| name);
                if let Some(name) = name {
                    let name = name.replace('-', "_");
                    package.needs.insert(name.clone(), name);
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().trim_matches('"');
            match (section.as_str(), key) {
                ("package", "name") => package.name = quoted(value).unwrap_or_default(),
                ("lib", "name") => package.library.0 = quoted(value),
                ("lib", "path") => package.library.1 = quoted(value),
                ("bin", "name" | "path") => {
                    let Some(last) = package.programs.last_mut() else {
                        continue;
                    };
                    match key {
                        "name" => last.0 = quoted(value),
                        _ => last.1 = quoted(value),
                    }
                }
                (section, _) if section.ends_with("dependencies") => {
                    let name = key.split('.').next().unwrap_or(key).replace('-', "_");
                    let real = value.split_once("package").and_then(|(_, at)| {
                        quoted(at.trim_start().strip_prefix('=')?)
                            .map(|name| name.replace('-', "_"))
                    });
                    package.needs.insert(name.clone(), real.unwrap_or(name));
                }
                (section, "package") => {
                    if let Some((_, name)) = section.rsplit_once("dependencies.")
                        && let Some(real) = quoted(value)
                    {
                        let real = real.replace('-', "_");
                        package.needs.insert(name.replace('-', "_"), real);
                    }
                }
                _ => {}
            }
        }
        (!package.name.is_empty() || !package.needs.is_empty()).then_some(package)
    }
}

/// A declaration, by its file and its place in that.
type Id = (usize, usize);

/// A scope, by its file and its place in that.
type Place = (usize, usize);

/// What a name can mean.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Found<'a> {
    Module(Place),
    One(Id),
    /// A type parameter.
    Open,
    /// Something that is not in the tree, by its last name.
    Outside(&'a str),
}

/// What an `impl` can be for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Owner<'a> {
    Here(Id),
    Outside(&'a str),
    Any,
}

/// The type of a value.
#[derive(Clone, Copy)]
struct Typed<'a> {
    of: Of<'a>,
    /// What it holds, and where that was written.
    holds: Option<(&'a Type, Place)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Of<'a> {
    Here(Id),
    /// Anything that has this trait.
    Trait(Id),
    Outside(&'a str),
}

/// Where a method can be called from.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Seen {
    Anywhere,
    /// Where this package is needed.
    Package(usize),
    /// In the crate that starts with this file.
    Crate(usize),
    /// In this module and those in it.
    Module(Place),
}

/// All files, in the order of their paths.
struct Files<'a>(Vec<&'a File>);

impl<'a> std::ops::Deref for Files<'a> {
    type Target = Vec<&'a File>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Files<'_> {
    /// Put one declaration with each key first. There can be thousands with one.
    fn arrange(&self, all: &mut Vec<Id>) {
        let key = |(file, place): &Id| self.0[*file].declared[*place].key.as_str();
        let mut met = HashSet::new();
        let (first, others): (Vec<Id>, Vec<Id>) = all.iter().partition(|one| met.insert(key(one)));
        *all = [first, others].concat();
        all.truncate(met.len().max(MANY));
    }
}

struct Tree<'a> {
    paths: Vec<&'a str>,
    files: Files<'a>,
    /// What each `use path::*` in a scope is of.
    globs: HashMap<Place, Vec<Found<'a>>>,
    /// What each file declares, by its scope and name.
    names: Vec<HashMap<(usize, &'a str), Vec<Found<'a>>>>,
    /// The modules that are files, and the modules that each file is one of.
    below: HashMap<(Place, &'a str), usize>,
    above: Vec<Vec<Place>>,
    /// The first file of each crate that a file is in.
    roots: Vec<Vec<usize>>,
    packages: Vec<Package>,
    package_of: Vec<Option<usize>>,
    libraries: HashMap<String, Vec<usize>>,
    /// The first file of each program, by its name and package.
    programs: BTreeMap<(String, usize), usize>,
    /// The first files of all crates, with whether others can use what is in it.
    crates: HashMap<usize, bool>,
    /// Whether the crates that a file is in are all known.
    is_placed: Vec<bool>,
    /// The packages that each one needs, with those that they need in turn. Nothing when
    /// that is too much to work out.
    needed: Vec<HashSet<usize>>,
    /// What each `impl` is for.
    owners: HashMap<Place, Owner<'a>>,
    members: HashMap<(Owner<'a>, &'a str), Vec<Id>>,
    /// Which traits of the tree each type has.
    traits: HashSet<(Owner<'a>, Id)>,
    /// What the types that have a trait have under a name because of it.
    having: HashMap<(Id, &'a str), Vec<Id>>,
    /// By its name, what a trait itself has, with the trait.
    offered: HashMap<&'a str, Vec<(Id, Id)>>,
    /// What a type has because a trait of somebody else asks for it.
    foreign: HashMap<Id, Vec<Id>>,
    /// The keys of all methods by their name.
    methods: BTreeMap<&'a str, Vec<&'a str>>,
    /// What can be called on a value under a name, all of it and by where it can.
    called: HashMap<&'a str, Vec<Id>>,
    called_in: HashMap<(Seen, &'a str), Vec<Id>>,
    /// The packages that have such a method for others, by its name.
    offering: HashMap<&'a str, BTreeSet<usize>>,
    /// By their name, and by their package as well.
    macros: HashMap<&'a str, Vec<Id>>,
    macros_of: HashMap<(Option<usize>, &'a str), Vec<Id>>,
    /// What is in no function and no type, by its name.
    loose: HashMap<&'a str, Vec<Id>>,
}

/// What Rust comes with, by the names of its crates.
const OWN: &[&str] = &["alloc", "core", "proc_macro", "std", "test"];

/// Types that hold something of any type, so what they are made of says nothing.
const WRAPS: &[&str] = &[
    "Arc", "Box", "Cell", "Cow", "LazyLock", "Mutex", "Once", "OnceCell", "OnceLock", "Option",
    "Pin", "Rc", "RefCell", "Result", "RwLock", "Some", "Ok", "Err", "Default", "From", "Into",
    "Iterator", "Self", "Weak",
];

/// What `NUMBER` can be.
const NUMBERS: &[&str] = &[
    "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize", "u128", "u16", "u32", "u64", "u8",
    "usize",
];

/// Types that hold nothing of this tree, whatever is taken out of them.
const PLAIN: &[&str] = &[
    "", NUMBER, "()", "Command", "Duration", "Instant", "OsString", "Path", "PathBuf", "Regex",
    "String", "Value", "bool", "char", "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize",
    "str", "u128", "u16", "u32", "u64", "u8", "usize",
];

/// What gives anything at all, whatever it is called on.
const GIVES_ANY: &[&str] = &[
    "and_then",
    "fold",
    "into",
    "map",
    "map_or",
    "map_or_else",
    "parse",
    "then",
    "then_some",
    "try_into",
    "with",
];

/// The methods of what holds something that give the same with the same in it.
const GIVES_SAME: &[&str] = &[
    "as_deref",
    "as_deref_mut",
    "as_mut",
    "as_ref",
    "as_slice",
    "borrow",
    "borrow_mut",
    "by_ref",
    "chain",
    "clone",
    "cloned",
    "collect",
    "copied",
    "drain",
    "err",
    "filter",
    "inspect",
    "into_iter",
    "into_values",
    "iter",
    "iter_mut",
    "lock",
    "ok",
    "or",
    "or_else",
    "peekable",
    "read",
    "rev",
    "skip",
    "skip_while",
    "step_by",
    "take",
    "take_while",
    "to_owned",
    "to_vec",
    "values",
    "values_mut",
    "write",
];

/// Those that give one of what it holds.
const GIVES_ONE: &[&str] = &[
    "expect",
    "find",
    "first",
    "first_mut",
    "get",
    "get_mut",
    "get_or_init",
    "get_or_insert_with",
    "into_inner",
    "last",
    "last_mut",
    "max_by_key",
    "min_by_key",
    "next",
    "next_back",
    "nth",
    "or_default",
    "or_insert",
    "or_insert_with",
    "peek",
    "pop",
    "pop_back",
    "pop_front",
    "remove",
    "swap_remove",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
];

/// The macros that come with Rust. One of the tree can have the name of such a one only
/// in its own package.
const MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "cfg",
    "concat",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "env",
    "eprint",
    "eprintln",
    "format",
    "format_args",
    "include",
    "include_bytes",
    "include_str",
    "line",
    "matches",
    "option_env",
    "panic",
    "print",
    "println",
    "stringify",
    "thread_local",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

/// Whether a path that starts with this says itself that it leads to something here.
fn is_here(first: &str) -> bool {
    matches!(first, "crate" | "$crate" | "self" | "super" | "Self")
}

/// How many declarations are looked at to see that there are more than those. A list has
/// one with each key first, so none is overlooked that would have been told apart.
const MANY: usize = FEW + 1;

/// How many scopes and modules are looked through for one mention.
const MOST_LOOKED: usize = 400;

/// What the names in a file were found to mean, by the module they stand in.
#[derive(Default)]
struct Known<'a> {
    names: RefCell<HashMap<(Place, &'a str), Vec<Found<'a>>>>,
    methods: RefCell<HashMap<(Place, &'a str), Vec<Id>>>,
    /// What the first `use` of something outside the tree is of.
    outside: RefCell<HashMap<Place, Option<String>>>,
}

/// How much is left of that, and the types that were passed on the way.
struct Search<'a, 'k> {
    left: Cell<usize>,
    passed: Cell<Vec<Id>>,
    /// Not in a search that is made for another one, or that would have no end.
    known: Option<&'k Known<'a>>,
}

impl<'a, 'k> Search<'a, 'k> {
    fn new(known: Option<&'k Known<'a>>) -> Self {
        Self {
            left: Cell::new(MOST_LOOKED),
            passed: Cell::new(Vec::new()),
            known,
        }
    }

    fn step(&self) -> bool {
        let left = self.left.get();
        self.left.set(left.saturating_sub(1));
        left > 0
    }

    fn is_over(&self) -> bool {
        self.left.get() == 0
    }

    fn pass(&self, one: Id) {
        let mut passed = self.passed.take();
        passed.push(one);
        self.passed.set(passed);
    }
}

impl<'a> Tree<'a> {
    fn of(files: &'a HashMap<String, File>, root: Option<&Path>) -> Self {
        let sorted: BTreeMap<&str, &File> =
            files.iter().map(|(f, one)| (f.as_str(), one)).collect();
        let (paths, files): (Vec<&str>, Vec<&File>) = sorted.into_iter().unzip();
        let known: HashMap<&str, usize> = paths.iter().enumerate().map(|(i, p)| (*p, i)).collect();
        let (count, files) = (files.len(), Files(files));
        let mut tree = Self {
            names: Vec::with_capacity(count),
            below: HashMap::new(),
            above: vec![Vec::new(); count],
            roots: Vec::new(),
            packages: Vec::new(),
            package_of: vec![None; count],
            libraries: HashMap::new(),
            programs: BTreeMap::new(),
            crates: HashMap::new(),
            is_placed: Vec::new(),
            globs: HashMap::new(),
            needed: Vec::new(),
            owners: HashMap::new(),
            members: HashMap::new(),
            traits: HashSet::new(),
            having: HashMap::new(),
            offered: HashMap::new(),
            foreign: HashMap::new(),
            methods: BTreeMap::new(),
            called: HashMap::new(),
            called_in: HashMap::new(),
            offering: HashMap::new(),
            macros: HashMap::new(),
            macros_of: HashMap::new(),
            loose: HashMap::new(),
            paths,
            files,
        };
        if let Some(root) = root {
            tree.find_packages(root, &known);
        }
        tree.find_modules(&known);
        tree.find_names();
        tree.find_globs();
        tree.find_members();
        tree
    }

    fn find_packages(&mut self, root: &Path, known: &HashMap<&'a str, usize>) {
        let mut at = HashMap::new();
        for (directory, text) in beside(root, self.paths.iter().copied(), "Cargo.toml") {
            let Some(package) = Package::of(&text) else {
                continue;
            };
            let place = self.packages.len();
            // That of a workspace only says what the dependencies of the others are called.
            if package.name.is_empty() {
                self.packages.push(package);
                continue;
            }
            let within = |path: &str| {
                let path = format!("{directory}/{}", path.trim_start_matches("./"));
                known.get(path.trim_start_matches('/')).copied()
            };
            let named = package.name.replace('-', "_");
            let name = package
                .library
                .0
                .as_ref()
                .map(|name| name.replace('-', "_"));
            let library = package.library.1.as_deref().unwrap_or("src/lib.rs");
            if let Some(file) = within(library) {
                let all = self.libraries.entry(name.unwrap_or(named)).or_default();
                all.push(file);
                self.crates.insert(file, true);
            }
            let main = within("src/main.rs");
            self.programs
                .extend(main.map(|file| ((package.name.clone(), place), file)));
            for (name, path) in &package.programs {
                let Some(name) = name else {
                    continue;
                };
                let usual = [
                    format!("src/bin/{name}.rs"),
                    format!("src/bin/{name}/main.rs"),
                    "src/main.rs".to_string(),
                ];
                let file = match path {
                    Some(path) => within(path),
                    None => usual.iter().find_map(|path| within(path)),
                };
                self.programs
                    .extend(file.map(|file| ((name.clone(), place), file)));
            }
            at.insert(directory, place);
            self.packages.push(package);
        }
        for file in 0..self.paths.len() {
            let mut directory = above(self.paths[file]);
            let found = loop {
                if let Some(place) = at.get(directory) {
                    break Some((*place, directory.len()));
                }
                if directory.is_empty() {
                    break None;
                }
                directory = above(directory);
            };
            let Some((place, long)) = found else {
                continue;
            };
            self.package_of[file] = Some(place);
            let within = self.paths[file][long..].trim_start_matches('/');
            // `src/bin/tool.rs` and `src/bin/tool/main.rs` are programs without a word.
            let name = within.strip_prefix("src/bin/").and_then(|name| {
                name.strip_suffix("/main.rs")
                    .or_else(|| name.strip_suffix(".rs"))
            });
            if let Some(name) = name.filter(|name| !name.contains('/')) {
                self.programs
                    .entry((name.to_string(), place))
                    .or_insert(file);
            }
            // `tests/outside.rs` and `tests/outside/main.rs` are crates of their own.
            let one = ["tests/", "examples/", "benches/"]
                .iter()
                .find_map(|of| within.strip_prefix(of));
            let is_one = one.is_some_and(|one| {
                let one = one
                    .strip_suffix("/main.rs")
                    .or_else(|| one.strip_suffix(".rs"));
                one.is_some_and(|one| !one.contains('/'))
            });
            if is_one || within == "build.rs" {
                self.crates.entry(file).or_insert(false);
            }
        }
        for file in self.programs.values() {
            self.crates.entry(*file).or_insert(false);
        }
        self.find_needs();
    }

    /// Which packages each package can use something of.
    fn find_needs(&mut self) {
        // `name.workspace = true` can be called otherwise where that one is said.
        let mut renamed: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut named: HashMap<String, Vec<usize>> = HashMap::new();
        for (place, package) in self.packages.iter().enumerate() {
            named
                .entry(package.name.replace('-', "_"))
                .or_default()
                .push(place);
            for (name, real) in package.needs.iter().filter(|(name, real)| name != real) {
                renamed
                    .entry(name.clone())
                    .or_default()
                    .insert(real.clone());
            }
        }
        for package in &mut self.packages {
            for (name, real) in &mut package.needs {
                if name == real
                    && !named.contains_key(name)
                    && let Some(others) = renamed.get(name)
                    && let Some(other) = others.iter().find(|other| named.contains_key(*other))
                {
                    real.clone_from(other);
                }
            }
        }
        let needs = |package: &usize| {
            let needs = self.packages[*package].needs.values();
            needs
                .filter_map(|name| named.get(name))
                .flatten()
                .copied()
                .collect::<Vec<usize>>()
        };
        let direct: Vec<Vec<usize>> = (0..self.packages.len()).map(|one| needs(&one)).collect();
        // Thousands with a hundred each are fewer. Without a list, each can need any.
        if direct.len() * direct.iter().map(Vec::len).sum::<usize>() > 200_000_000 {
            return;
        }
        let all = (0..direct.len()).into_par_iter().map(|one| {
            let (mut met, mut next) = (HashSet::from([one]), vec![one]);
            while let Some(one) = next.pop() {
                next.extend(direct[one].iter().filter(|needed| met.insert(**needed)));
            }
            met
        });
        self.needed = all.collect();
    }

    /// Which file each `mod name;` means.
    fn find_modules(&mut self, known: &HashMap<&'a str, usize>) {
        for (file, one) in self.files.iter().enumerate() {
            let directory = above(self.paths[file]);
            let name = self.paths[file][directory.len()..].trim_start_matches('/');
            let stem = name.strip_suffix(".rs").unwrap_or(name);
            let is_first = matches!(stem, "lib" | "main" | "mod");
            for (scope, made) in one.scopes.iter().enumerate() {
                if made.files.is_empty() {
                    continue;
                }
                let mut around = Vec::new();
                let mut at = scope;
                while at != 0 {
                    around.push(one.scopes[at].name.as_str());
                    at = one.scopes[at].parent;
                }
                around.reverse();
                // The file `a.rs` has its modules in `a/`, unless a crate starts with it.
                let own = [&[stem][..], &around].concat().join("/");
                let beside = around.join("/");
                for (name, path) in &made.files {
                    let find = |within: &str, path: &str| {
                        let whole = format!("{directory}/{within}/{path}");
                        let mut parts: Vec<&str> = Vec::new();
                        for part in whole.split('/').filter(|part| !matches!(*part, "" | ".")) {
                            match part {
                                ".." => drop(parts.pop()),
                                _ => parts.push(part),
                            }
                        }
                        known.get(parts.join("/").as_str()).copied()
                    };
                    let usual = |within: &str| {
                        let file = find(within, &format!("{name}.rs"));
                        file.or_else(|| find(within, &format!("{name}/mod.rs")))
                    };
                    let found = match path {
                        Some(path) => find(&beside, path).or_else(|| find(&own, path)),
                        None if is_first => usual(&beside),
                        None => usual(&own).or_else(|| usual(&beside)),
                    };
                    if let Some(found) = found.filter(|found| *found != file) {
                        self.below.insert(((file, scope), name.as_str()), found);
                        if self.above[found].len() < FEW {
                            self.above[found].push((file, scope));
                        }
                    }
                }
            }
        }
        let first = |file: usize| {
            let (mut found, mut met) = (BTreeSet::new(), BTreeSet::from([file]));
            let (mut next, mut is_all) = (vec![file], true);
            while let Some(file) = next.pop() {
                if self.above[file].is_empty() {
                    is_all &= self.crates.contains_key(&file);
                    found.insert(file);
                }
                is_all &= self.above[file].len() < FEW;
                if met.len() < 4 * LONGEST_PATH {
                    let above = self.above[file].iter().map(|(above, _)| *above);
                    next.extend(above.filter(|above| met.insert(*above)));
                } else {
                    is_all = false;
                }
            }
            is_all &= !found.is_empty() && found.len() < FEW;
            (found.into_iter().take(FEW).collect::<Vec<usize>>(), is_all)
        };
        (self.roots, self.is_placed) = (0..self.files.len()).map(first).unzip();
    }

    fn find_names(&mut self) {
        for (file, one) in self.files.iter().enumerate() {
            let mut names: HashMap<(usize, &str), Vec<Found>> = HashMap::new();
            for (scope, made) in one.scopes.iter().enumerate().skip(1) {
                if made.around == Around::Module {
                    let all = names.entry((made.parent, &made.name)).or_default();
                    all.push(Found::Module((file, scope)));
                }
            }
            for (place, declared) in one.declared.iter().enumerate() {
                let (id, name) = ((file, place), declared.name.as_str());
                let around = one.scopes[declared.scope].around;
                match declared.what {
                    What::Impl => continue,
                    What::Macro => {
                        self.macros.entry(name).or_default().push(id);
                        let of = (self.package_of[file], name);
                        self.macros_of.entry(of).or_default().push(id);
                    }
                    _ => {
                        let all = names.entry((declared.scope, name)).or_default();
                        all.push(Found::One(id));
                    }
                }
                if around == Around::Module {
                    self.loose.entry(name).or_default().push(id);
                }
            }
            // All of one name in one scope have one key, whatever their number.
            for all in names.values_mut() {
                all.sort_unstable();
                all.truncate(4 * FEW);
            }
            self.names.push(names);
        }
        for all in self.macros.values_mut().chain(self.macros_of.values_mut()) {
            self.files.arrange(all);
        }
        let below: Vec<_> = self.below.iter().map(|(at, file)| (*at, *file)).collect();
        for (((file, scope), name), found) in below {
            let all = self.names[file].entry((scope, name)).or_default();
            all.push(Found::Module((found, 0)));
        }
    }

    /// What is meant by the path of each glob. It can be in what another glob has, so this
    /// is done again with what was found, and not by looking for it in all of them.
    fn find_globs(&mut self) {
        for _ in 0..2 {
            let tree = &*self;
            let all = (0..tree.files.len()).into_par_iter().flat_map_iter(|file| {
                let scopes = tree.files[file].scopes.iter().enumerate();
                let scopes = scopes.filter(|(_, scope)| !scope.globs.is_empty());
                scopes.map(move |(at, scope)| {
                    let of = |path: &'a Vec<String>| {
                        tree.path((file, at), path, None, &Search::new(None))
                    };
                    let mut found: Vec<Found> = scope.globs.iter().flat_map(of).collect();
                    found.retain(|one| *one != Found::Module((file, at)));
                    found.sort_unstable();
                    found.dedup();
                    ((file, at), found)
                })
            });
            self.globs = all.collect();
        }
    }

    /// Whose each method is.
    fn find_members(&mut self) {
        let tree = &*self;
        let all = (0..tree.files.len()).into_par_iter().flat_map_iter(|file| {
            let scopes = tree.files[file].scopes.iter().enumerate();
            let made = scopes.filter(|(_, scope)| scope.around == Around::Impl);
            made.map(move |(at, scope)| {
                let place = (file, at);
                let search = Search::new(None);
                let owner = scope.of.as_ref().map(|of| {
                    let named = of.path.last().map_or("", String::as_str);
                    match tree.typed_as(place, of, &search).map(|typed| typed.of) {
                        Some(Of::Here(one)) => Owner::Here(one),
                        Some(Of::Outside(name)) => Owner::Outside(name),
                        _ if of.path.len() == 1 && scope.open_types.contains(named) => Owner::Any,
                        _ => Owner::Outside(named),
                    }
                });
                let by = scope.by.as_ref().map(|by| {
                    let found = tree.path(place, by, None, &search).into_iter();
                    found.filter_map(|one| tree.is(one, What::Trait)).next()
                });
                (place, owner.unwrap_or(Owner::Any), by)
            })
        });
        let all: Vec<_> = all.collect();
        let by: HashMap<Place, Option<Option<Id>>> =
            all.iter().map(|(at, _, by)| (*at, *by)).collect();
        self.owners = all.iter().map(|(at, owner, _)| (*at, *owner)).collect();
        for (_, owner, by) in &all {
            if let Some(Some(by)) = by {
                self.traits.insert((*owner, *by));
            }
        }
        for (file, one) in self.files.iter().enumerate() {
            for (place, declared) in one.declared.iter().enumerate() {
                let (id, at) = ((file, place), (file, declared.scope));
                let scope = &one.scopes[declared.scope];
                if !matches!(scope.around, Around::Impl | Around::Trait)
                    || declared.what == What::Impl
                {
                    continue;
                }
                let name = declared.name.as_str();
                self.methods.entry(name).or_default().push(&declared.key);
                if declared.is_method {
                    self.called.entry(name).or_default().push(id);
                    let is_own = scope.around == Around::Impl && scope.by.is_none();
                    for seen in self.seen(at, declared.reach, is_own) {
                        self.called_in.entry((seen, name)).or_default().push(id);
                        if let Seen::Package(package) = seen {
                            self.offering.entry(name).or_default().insert(package);
                        }
                    }
                }
                if let Some(own) = scope.one {
                    let all = self.offered.entry(name).or_default();
                    all.push(((file, own), id));
                    continue;
                }
                let owner = self.owners[&at];
                self.members.entry((owner, name)).or_default().push(id);
                match (by[&at], owner) {
                    (Some(Some(by)), _) => {
                        self.having.entry((by, name)).or_default().push(id);
                    }
                    (Some(None), Owner::Here(of)) => {
                        self.foreign.entry(of).or_default().push(id);
                    }
                    _ => {}
                }
            }
        }
        for keys in self.methods.values_mut() {
            keys.sort_unstable();
            keys.dedup();
        }
        let all = self.members.values_mut().chain(self.having.values_mut());
        for all in all
            .chain(self.called.values_mut())
            .chain(self.called_in.values_mut())
        {
            self.files.arrange(all);
        }
    }

    /// From where a method in this scope can be called. What a trait asks for goes along
    /// with the trait, which can be anywhere.
    fn seen(&self, place: Place, reach: Reach, is_own: bool) -> Vec<Seen> {
        let file = place.0;
        let Some(package) = self.package_of[file].filter(|_| is_own && self.is_placed[file]) else {
            return vec![Seen::Anywhere];
        };
        let roots = &self.roots[file];
        match reach {
            Reach::Module => vec![Seen::Module(self.module_of(place))],
            Reach::All if roots.iter().any(|root| self.crates[root]) => {
                vec![Seen::Package(package)]
            }
            _ => roots.iter().map(|root| Seen::Crate(*root)).collect(),
        }
    }

    fn one(&self, (file, place): Id) -> &'a Declared {
        &self.files[file].declared[place]
    }

    fn at(&self, (file, scope): Place) -> &'a Scope {
        &self.files[file].scopes[scope]
    }

    fn is(&self, found: Found, what: What) -> Option<Id> {
        match found {
            Found::One(one) if self.one(one).what == what => Some(one),
            _ => None,
        }
    }

    /// The module that a scope is in.
    fn module_of(&self, (file, mut scope): Place) -> Place {
        while self.at((file, scope)).around != Around::Module {
            scope = self.at((file, scope)).parent;
        }
        (file, scope)
    }

    /// The modules around the one that a scope is in.
    fn around(&self, place: Place) -> Vec<Found<'a>> {
        let (file, scope) = self.module_of(place);
        if scope == 0 {
            let above = self.above[file].iter();
            return above.map(|above| Found::Module(*above)).collect();
        }
        let parent = self.at((file, scope)).parent;
        vec![Found::Module(self.module_of((file, parent)))]
    }

    /// The type that `Self` is.
    fn own(&self, (file, mut scope): Place) -> Option<Found<'a>> {
        loop {
            let at = self.at((file, scope));
            if let Some(one) = at.one {
                return Some(Found::One((file, one)));
            }
            if at.around == Around::Impl {
                return match self.owners.get(&(file, scope))? {
                    Owner::Here(one) => Some(Found::One(*one)),
                    Owner::Outside(name) => Some(Found::Outside(name)),
                    Owner::Any => Some(Found::Open),
                };
            }
            if scope == 0 {
                return None;
            }
            scope = at.parent;
        }
    }

    /// What `name` is in a scope, without those around it.
    fn inside(&self, at: Place, name: &str, uses: bool, search: &Search<'a, '_>) -> Vec<Found<'a>> {
        if !search.step() {
            return Vec::new();
        }
        if let Some(found) = self.names[at.0].get(&(at.1, name)) {
            return found.clone();
        }
        let scope = self.at(at);
        if let Some(paths) = scope.uses.get(name).filter(|_| uses) {
            let mut found = Vec::new();
            for path in paths {
                let mut some = self.path(at, path, Some(name), search);
                let is_unexplained = some.is_empty();
                if is_unexplained {
                    some = self.guessed(path, search);
                }
                // Nothing here says that it is of this tree, so it can be of another one.
                if is_unexplained && !is_here(&path[0]) {
                    some.extend(path.last().map(|last| Found::Outside(last)));
                }
                found.extend(some);
            }
            return found;
        }
        let mut is_outside = false;
        for one in self.globs.get(&at).into_iter().flatten() {
            let found = match *one {
                Found::Module(module) => self.inside(module, name, true, search),
                Found::One(one) if self.one(one).variants.contains(name) => vec![Found::One(one)],
                Found::Outside(_) => vec![Found::Outside("")],
                _ => continue,
            };
            match found[..] {
                [] if search.is_over() => break,
                [] => {}
                [Found::Outside("")] => is_outside = true,
                _ => return found,
            }
        }
        // It can be one of those that a crate outside of the tree offers.
        is_outside
            .then_some(Found::Outside(""))
            .into_iter()
            .collect()
    }

    /// What `name` means where it stands alone, or first in a path. Without `uses` it is
    /// what a `use` gives that name, which does not explain itself.
    fn alone(
        &self,
        (file, mut scope): Place,
        name: &'a str,
        uses: bool,
        search: &Search<'a, '_>,
    ) -> Vec<Found<'a>> {
        let mut is_outside = false;
        loop {
            let at = self.at((file, scope));
            if at.open_types.contains(name) {
                return vec![Found::Open];
            }
            if at.around == Around::Module {
                break;
            }
            // The methods of a type are not there by their names alone.
            if at.around == Around::Function {
                let found = self.inside((file, scope), name, uses, search);
                match found[..] {
                    [] => {}
                    [Found::Outside("")] => is_outside = true,
                    _ => return found,
                }
            }
            scope = at.parent;
        }
        let found = match search.known.filter(|_| uses) {
            Some(known) => self.known((file, scope), name, known),
            None => self.of_module((file, scope), name, uses, search),
        };
        match found.is_empty() && is_outside {
            true => vec![Found::Outside("")],
            false => found,
        }
    }

    /// What `name` means in a module, looked up once for all mentions in a file.
    fn known(&self, module: Place, name: &'a str, known: &Known<'a>) -> Vec<Found<'a>> {
        if let Some(found) = known.names.borrow().get(&(module, name)) {
            return found.clone();
        }
        let found = self.of_module(module, name, true, &Search::new(None));
        known
            .names
            .borrow_mut()
            .insert((module, name), found.clone());
        found
    }

    fn of_module(
        &self,
        (file, scope): Place,
        name: &str,
        uses: bool,
        search: &Search<'a, '_>,
    ) -> Vec<Found<'a>> {
        let found = self.inside((file, scope), name, uses, search);
        let is_outside = match found[..] {
            [] => false,
            [Found::Outside("")] => true,
            _ => return found,
        };
        let package = self.package_of[file].map(|package| &self.packages[package]);
        let needs = package.and_then(|package| package.needs.get(name));
        let real = needs.map_or(name, String::as_str);
        if let Some(files) = self.libraries.get(real) {
            let files = files.iter().take(FEW);
            return files.map(|file| Found::Module((*file, 0))).collect();
        }
        // A path once started at the first file of the crate.
        for root in &self.roots[file] {
            if (*root, 0) != (file, scope) {
                let found = self.inside((*root, 0), name, uses, search);
                if !found.is_empty() && !matches!(found[..], [Found::Outside("")]) {
                    return found;
                }
            }
        }
        let own = PRELUDE.iter().chain(OWN).find(|own| **own == name);
        match own {
            Some(own) => vec![Found::Outside(own)],
            None if needs.is_some() || is_outside => vec![Found::Outside("")],
            None => Vec::new(),
        }
    }

    /// What a path means that is written in a scope. `bound` is the name that a `use`
    /// gives it there, which does not explain itself.
    fn path(
        &self,
        place: Place,
        path: &'a [String],
        bound: Option<&str>,
        search: &Search<'a, '_>,
    ) -> Vec<Found<'a>> {
        let Some((first, rest)) = path.split_first() else {
            return Vec::new();
        };
        if !search.step() {
            return Vec::new();
        }
        let mut found = match first.as_str() {
            "crate" | "$crate" => {
                let roots = self.roots[place.0].iter();
                roots.map(|root| Found::Module((*root, 0))).collect()
            }
            "self" => vec![Found::Module(self.module_of(place))],
            "super" => self.around(place),
            "Self" => self.own(place).into_iter().collect(),
            name => self.alone(place, name, bound != Some(name), search),
        };
        for name in rest {
            let from = std::mem::take(&mut found);
            for one in from.into_iter().take(2 * FEW) {
                found.extend(self.below(one, name, search));
            }
            found.sort_unstable();
            found.dedup();
        }
        found
    }

    /// What `name` is in one of these: `Gate::name`, `gate::name`.
    fn below(&self, found: Found<'a>, name: &'a str, search: &Search<'a, '_>) -> Vec<Found<'a>> {
        let ones = |all: &[Id]| all.iter().map(|one| Found::One(*one)).collect::<Vec<_>>();
        match found {
            Found::Module(at) if name == "super" => self.around(at),
            Found::Module(at) => self.inside(at, name, true, search),
            Found::Open => vec![Found::Open],
            Found::Outside(of) => {
                let found = self.members_of(Owner::Outside(of), name);
                match found.is_empty() {
                    true if name.starts_with(char::is_uppercase) => vec![Found::Outside(name)],
                    true => vec![Found::Outside(of)],
                    false => ones(&found),
                }
            }
            Found::One(one) => match self.one(one).what {
                What::Type => {
                    search.pass(one);
                    // A variant, or something that a macro makes.
                    match self.members_of(Owner::Here(one), name) {
                        found if found.is_empty() => vec![Found::One(one)],
                        found => ones(&found),
                    }
                }
                What::Trait => {
                    search.pass(one);
                    match self.members_by(one, name) {
                        found if found.is_empty() => vec![Found::One(one)],
                        found => ones(&found),
                    }
                }
                What::Alias if search.step() => {
                    search.pass(one);
                    let at = (one.0, self.one(one).inner);
                    let of = self.one(one).gives.as_ref();
                    match of
                        .and_then(|of| self.typed_as(at, of, search))
                        .map(|typed| typed.of)
                    {
                        Some(Of::Here(of) | Of::Trait(of)) => {
                            self.below(Found::One(of), name, search)
                        }
                        Some(Of::Outside(of)) => self.below(Found::Outside(of), name, search),
                        None => vec![Found::Open],
                    }
                }
                _ => Vec::new(),
            },
        }
    }

    /// What a type has under a name: its own, or else what a trait gives it. Of many no
    /// more than show that they are many.
    fn members_of(&self, owner: Owner<'a>, name: &str) -> Vec<Id> {
        let own = |owner| {
            self.members
                .get(&(owner, name))
                .into_iter()
                .flatten()
                .copied()
        };
        let offered = self.offered.get(name).map_or(&[][..], |all| all.as_slice());
        let given = |owner| {
            let given = offered
                .iter()
                .filter(move |(by, _)| self.traits.contains(&(owner, *by)));
            given.map(|(_, one)| *one)
        };
        let mut found: Vec<Id> = own(owner).take(MANY).collect();
        if found.is_empty() {
            found.extend(given(owner).take(MANY));
        }
        if found.is_empty() {
            found.extend(own(Owner::Any).chain(given(Owner::Any)).take(MANY));
        }
        found
    }

    /// What a value has under a name that is only known to have a trait.
    fn members_by(&self, by: Id, name: &str) -> Vec<Id> {
        let having = self.having.get(&(by, name)).into_iter().flatten().copied();
        let offered = self.offered.get(name).into_iter().flatten();
        let own = offered.filter(|(of, _)| *of == by).map(|(_, one)| *one);
        own.take(1).chain(having).take(MANY).collect()
    }

    /// What the type is that is written in a scope.
    fn typed_as(&self, place: Place, of: &'a Type, search: &Search<'a, '_>) -> Option<Typed<'a>> {
        let last = of.path.last()?.as_str();
        let holds = of.holds.as_deref().map(|holds| (holds, place));
        if matches!(last, "[]" | "()" | NUMBER) {
            return Some(Typed {
                of: Of::Outside(last),
                holds,
            });
        }
        let mut found = self.path(place, &of.path, None, search);
        if found.is_empty() {
            found = self.guessed(&of.path, search);
        }
        let plain = |of| Some(Typed { of, holds });
        match *found.first()? {
            Found::Outside(_) => plain(Of::Outside(last)),
            Found::One(one) => match self.one(one).what {
                What::Type => plain(Of::Here(one)),
                What::Trait => plain(Of::Trait(one)),
                What::Alias if search.step() => {
                    let inner = (one.0, self.one(one).inner);
                    let mut typed = self.typed_as(inner, self.one(one).gives.as_ref()?, search)?;
                    // `type Result<T> = std::result::Result<T, Error>`
                    let is_given = |(held, _): (&Type, Place)| {
                        held.path.len() == 1 && self.at(inner).open_types.contains(&held.path[0])
                    };
                    if typed.holds.is_some_and(is_given) {
                        typed.holds = holds;
                    }
                    Some(typed)
                }
                _ => None,
            },
            Found::Module(_) | Found::Open => None,
        }
    }

    /// What a path can mean that no module and no `use` explains: what has its name.
    fn guessed(&self, path: &'a [String], search: &Search<'a, '_>) -> Vec<Found<'a>> {
        let Some((first, rest)) = path.split_first().filter(|(first, _)| *first != "Self") else {
            return Vec::new();
        };
        let mut found = match self.loose.get(first.as_str()) {
            Some(all) if all.len() <= FEW => all.iter().map(|one| Found::One(*one)).collect(),
            Some(_) => return Vec::new(),
            // Of a module that nothing declares, what is in it.
            None => match rest.iter().position(|name| !is_here(name)) {
                Some(at) if first.starts_with(|c: char| c.is_lowercase() || c == '$') => {
                    return self.guessed(&rest[at..], search);
                }
                _ => return Vec::new(),
            },
        };
        for name in rest {
            let from: Vec<Found> = std::mem::take(&mut found);
            found = from
                .into_iter()
                .flat_map(|one| self.below(one, name, search))
                .collect();
        }
        found
    }

    /// What a value is.
    fn typed(&self, place: Place, value: &'a Value, search: &Search<'a, '_>) -> Option<Typed<'a>> {
        let alone = |of| Typed { of, holds: None };
        let mut now = match &value.root {
            Root::Own => match self.own(place)? {
                Found::One(one) if self.one(one).what == What::Trait => alone(Of::Trait(one)),
                Found::One(one) => alone(Of::Here(one)),
                Found::Outside(name) => alone(Of::Outside(name)),
                _ => return None,
            },
            Root::Is(of) => self.typed_as(place, of, search)?,
            Root::Call(path) | Root::Path(path) => {
                let is_call = matches!(value.root, Root::Call(_));
                let mut found = self.path(place, path, None, search);
                if found.is_empty() {
                    found = self.guessed(path, search);
                }
                let own = match path.len() {
                    // `Gate::new` in a trait gives the one that it is called on.
                    2.. => self.path(place, &path[..path.len() - 1], None, search),
                    _ => Vec::new(),
                };
                let own = own.into_iter().find_map(|one| self.is(one, What::Type));
                self.given(&found, is_call, own.map(|own| alone(Of::Here(own))), search)?
            }
        };
        for step in &value.steps {
            now = self.after(now, step, search)?;
        }
        Some(now)
    }

    /// What all of these give when they are called, or are when they are not.
    fn given(
        &self,
        found: &[Found<'a>],
        is_call: bool,
        own: Option<Typed<'a>>,
        search: &Search<'a, '_>,
    ) -> Option<Typed<'a>> {
        let alone = |of| Typed { of, holds: None };
        let mut all: Option<Typed> = None;
        for one in found {
            let typed = match *one {
                Found::One(one) => {
                    let declared = self.one(one);
                    let inner = (one.0, declared.inner);
                    match declared.what {
                        What::Type => alone(Of::Here(one)),
                        What::Function if is_call => match &declared.gives {
                            Some(of) if of.path == ["Self"] && self.is_in_trait(one) => own?,
                            Some(of) => self.typed_as(inner, of, search)?,
                            None => return None,
                        },
                        What::Constant if !is_call => {
                            self.typed_as(inner, declared.gives.as_ref()?, search)?
                        }
                        _ => return None,
                    }
                }
                Found::Outside(name)
                    if name.starts_with(char::is_uppercase) && !WRAPS.contains(&name) =>
                {
                    // What a `Vec` holds that was just made is not known.
                    alone(Of::Outside(name))
                }
                _ => return None,
            };
            // Each system can have one of its own.
            if all.is_some_and(|all| all.of != typed.of) {
                return None;
            }
            all = Some(typed);
        }
        all
    }

    fn is_in_trait(&self, one: Id) -> bool {
        self.at((one.0, self.one(one).scope)).around == Around::Trait
    }

    fn after(&self, now: Typed<'a>, step: &'a Step, search: &Search<'a, '_>) -> Option<Typed<'a>> {
        if !search.step() {
            return None;
        }
        let held = || {
            let (of, place) = now.holds?;
            self.typed_as(place, of, search)
        };
        let plain = Typed {
            of: Of::Outside(""),
            holds: None,
        };
        match (step, now.of) {
            (Step::Field(name), Of::Here(one)) => {
                let declared = self.one(one);
                self.typed_as((one.0, declared.inner), declared.fields.get(name)?, search)
            }
            (Step::Field(_), _) => None,
            (Step::Unwrap, Of::Outside("Option" | "Result")) => held(),
            (Step::Unwrap, _) => Some(now),
            (Step::Each, Of::Outside(of)) if now.holds.is_none() => {
                PLAIN.contains(&of).then_some(plain)
            }
            (Step::Each, Of::Outside(_)) => held(),
            (Step::Each, _) => None,
            (Step::Method(name), of) => {
                let found = self.methods_on(of, name).unwrap_or_default();
                if !found.is_empty() {
                    let found: Vec<Found> = found.into_iter().map(Found::One).collect();
                    return self.given(&found, true, Some(now), search);
                }
                let name = name.as_str();
                let (is_same, is_one) = (GIVES_SAME.contains(&name), GIVES_ONE.contains(&name));
                match of {
                    // What holds something was looked through.
                    Of::Here(_) => (is_same || is_one).then_some(now),
                    Of::Trait(_) => is_same.then_some(now),
                    Of::Outside(_) if is_same => Some(now),
                    Of::Outside(_) if is_one && now.holds.is_some() => held(),
                    Of::Outside(of) if PLAIN.contains(&of) && !GIVES_ANY.contains(&name) => {
                        Some(plain)
                    }
                    Of::Outside(_) => None,
                }
            }
        }
    }

    /// The methods called `name` of a type: none when it has none of this tree, and
    /// nothing when that is not known.
    fn methods_on(&self, of: Of<'a>, name: &str) -> Option<Vec<Id>> {
        match of {
            Of::Here(one) => {
                let found = self.members_of(Owner::Here(one), name);
                // What it leads to has some as well.
                let leads_on = || self.members.contains_key(&(Owner::Here(one), "deref"));
                (!found.is_empty() || !leads_on()).then_some(found)
            }
            Of::Trait(one) => Some(self.members_by(one, name)).filter(|found| !found.is_empty()),
            Of::Outside(NUMBER) => {
                let all = NUMBERS
                    .iter()
                    .flat_map(|of| self.members_of(Owner::Outside(of), name));
                Some(all.collect())
            }
            Of::Outside(name_of) => Some(self.members_of(Owner::Outside(name_of), name)),
        }
    }

    /// The keys of these, or the name that all of them have when they are many.
    fn any_of(&self, found: &[Id], to: &mut BTreeSet<String>) {
        let found = &found[..found.len().min(MANY)];
        let keys: BTreeSet<&str> = found
            .iter()
            .map(|one| self.one(*one).key.as_str())
            .collect();
        match found.first() {
            Some(first) if keys.len() > FEW => {
                to.insert(self.one(*first).name.clone());
            }
            _ => to.extend(keys.into_iter().map(str::to_string)),
        }
    }

    /// Every method of this name that can be called in a scope on a value whose type is
    /// not known.
    fn callable(&self, place: Place, name: &'a str, known: &Known<'a>) -> Vec<Id> {
        let Some(all) = self.called.get(name) else {
            return Vec::new();
        };
        let Some(package) = self.package_of[place.0].filter(|_| self.is_placed[place.0]) else {
            return all.clone();
        };
        let module = self.module_of(place);
        if let Some(found) = known.methods.borrow().get(&(module, name)) {
            return found.clone();
        }
        let mut found: BTreeMap<&str, Id> = BTreeMap::new();
        let mut add = |seen: Seen| {
            for one in self.called_in.get(&(seen, name)).into_iter().flatten() {
                if found.len() < MANY {
                    found.entry(&self.one(*one).key).or_insert(*one);
                }
            }
            found.len() < MANY
        };
        let mut is_open = add(Seen::Anywhere);
        for root in &self.roots[place.0] {
            is_open = is_open && add(Seen::Crate(*root));
        }
        let (mut next, mut met) = (vec![module], HashSet::from([module]));
        while let Some(module) = next.pop().filter(|_| is_open) {
            is_open = add(Seen::Module(module));
            next.extend(
                self.around(module)
                    .into_iter()
                    .filter_map(|above| match above {
                        Found::Module(above) if above != module && met.insert(above) => Some(above),
                        _ => None,
                    }),
            );
        }
        for from in self.offering.get(name).into_iter().flatten() {
            let is_needed = self
                .needed
                .get(package)
                .is_none_or(|needed| needed.contains(from));
            if is_open && is_needed {
                is_open = add(Seen::Package(*from));
            }
        }
        let found: Vec<Id> = found.into_values().collect();
        known
            .methods
            .borrow_mut()
            .insert((module, name), found.clone());
        found
    }

    /// Every method of this name, for a type that is not known.
    fn member(&self, name: &str, to: &mut BTreeSet<String>) {
        match self.methods.get(name) {
            Some(keys) if keys.len() <= FEW => to.extend(keys.iter().map(|key| key.to_string())),
            Some(_) => drop(to.insert(name.to_string())),
            None => {}
        }
    }

    /// What a path is called outside of the tree, where a `use` or the path itself says it.
    fn outside(&self, (file, mut scope): Place, path: &[String]) -> Option<String> {
        let (first, rest) = path.split_first()?;
        let whole = loop {
            let at = self.at((file, scope));
            if let Some(whole) = at.uses.get(first).and_then(|all| all.first()) {
                break [whole, rest].concat();
            }
            if at.around == Around::Module {
                // `Vec::new` says nothing that every function does not.
                break path.to_vec();
            }
            scope = at.parent;
        };
        let is_crate = whole.len() > 1 && whole[0].starts_with(char::is_lowercase);
        (is_crate && !is_here(&whole[0])).then(|| whole.join("::"))
    }

    /// Something outside of the tree that is in sight here by a `use`. A name or a method
    /// that nothing in the tree explains can be from there.
    fn used_from_outside(&self, (file, mut scope): Place, known: &Known<'a>) -> Option<String> {
        loop {
            let at = self.at((file, scope));
            if !at.uses.is_empty() || !at.globs.is_empty() {
                let find = || {
                    let is_outside = |path: &&Vec<String>| {
                        let first = path[0].as_str();
                        !is_here(first)
                            && !self.libraries.contains_key(first)
                            && !self.names[file].contains_key(&(scope, first))
                    };
                    let named = at.uses.values().flatten().filter(|path| path.len() > 1);
                    let globs = at.globs.iter().filter(is_outside).min();
                    let glob = globs.map(|path| path.join("::") + "::*");
                    glob.or_else(|| Some(named.filter(is_outside).min()?.join("::")))
                };
                let mut outside = known.outside.borrow_mut();
                let found = outside.entry((file, scope)).or_insert_with(find);
                if found.is_some() {
                    return found.clone();
                }
            }
            if at.around == Around::Module {
                return None;
            }
            scope = at.parent;
        }
    }

    /// What a path leads to that was found, with the types it goes through.
    fn all_of(
        &self,
        path: &[String],
        found: &[Found],
        search: &Search<'a, '_>,
        to: &mut BTreeSet<String>,
    ) {
        if path.len() > 1 && found.contains(&Found::Open) {
            self.member(&path[path.len() - 1], to);
        }
        let ones = found.iter().filter_map(|one| match one {
            Found::One(one) => Some(*one),
            _ => None,
        });
        self.any_of(&ones.collect::<Vec<Id>>(), to);
        for one in search.passed.take() {
            to.insert(self.one(one).key.clone());
        }
    }

    /// Add what something mentions. Gives whether anything in the tree was meant.
    fn meant(
        &self,
        (file, one): (usize, &'a Declared),
        mention: &'a Mention,
        known: &Known<'a>,
        to: &mut BTreeSet<String>,
    ) -> bool {
        let place = (file, one.inner);
        let search = Search::new(Some(known));
        match mention {
            Mention::Path(path) => {
                let found = self.path(place, path, None, &search);
                let is_outside = |one: &Found| matches!(one, Found::Outside(_));
                if found.is_empty() || found.iter().any(is_outside) {
                    to.extend(self.outside(place, path));
                }
                if !found.is_empty() {
                    self.all_of(path, &found, &search, to);
                    return !found.iter().any(is_outside);
                }
                let search = Search::new(None);
                let found = self.guessed(path, &search);
                // When several have its name it can be any of those.
                if found.len() > 1 || found.is_empty() && self.loose.contains_key(path[0].as_str())
                {
                    to.insert(path[path.len() - 1].clone());
                } else {
                    self.all_of(path, &found, &search, to);
                }
                !found.is_empty()
            }
            Mention::Name(name) => {
                let found = self.alone(place, name, true, &search);
                if found.iter().any(|one| matches!(one, Found::Outside(_))) {
                    to.extend(self.outside(place, std::slice::from_ref(name)));
                }
                self.all_of(&[], &found, &search, to);
                true
            }
            Mention::Macro(path) => self.of_macro(place, path, &search, to),
            Mention::Method(name) => {
                let found = self.callable(place, name, known);
                self.any_of(&found, to);
                !found.is_empty()
            }
            Mention::On(value, name) => {
                let typed = self.typed(place, &one.values[*value], &search);
                let found = typed.and_then(|typed| self.methods_on(typed.of, name));
                let found = found.unwrap_or_else(|| self.callable(place, name, known));
                self.any_of(&found, to);
                !found.is_empty()
            }
            Mention::Program(name) => {
                let Some(package) = self.package_of[place.0] else {
                    return true;
                };
                let name = match name.is_empty() {
                    true => &self.packages[package].name,
                    false => name,
                };
                let own = self.programs.get(&(name.clone(), package));
                let any = || {
                    let mut all = self.programs.range((name.clone(), 0)..);
                    let next = all.next().filter(|((other, _), _)| other == name);
                    next.map(|(_, file)| file)
                };
                if let Some(file) = own.or_else(any) {
                    let main = self.names[*file].get(&(0, "main")).into_iter().flatten();
                    let main: Vec<Id> = main
                        .filter_map(|one| self.is(*one, What::Function))
                        .collect();
                    self.any_of(&main, to);
                }
                true
            }
        }
    }

    /// The macros that `path` can mean: those of the package, and else any of its name.
    fn of_macro(
        &self,
        place: Place,
        path: &'a [String],
        search: &Search<'a, '_>,
        to: &mut BTreeSet<String>,
    ) -> bool {
        let name = path[path.len() - 1].as_str();
        let mut from = self.package_of[place.0];
        if path.len() > 1 {
            let of = self.alone(place, &path[0], true, search);
            let file = of.iter().find_map(|one| match one {
                Found::Module((file, _)) => Some(*file),
                _ => None,
            });
            if let Some(file) = file {
                from = self.package_of[file];
            } else if !is_here(&path[0]) {
                to.extend(self.outside(place, path));
                return false;
            }
        }
        if let Some(own) = self.macros_of.get(&(from, name)) {
            self.any_of(own, to);
            return true;
        }
        if MACROS.contains(&name) {
            return true;
        }
        if let Some(all) = self.macros.get(name) {
            self.any_of(all, to);
            return true;
        }
        // An attribute or a macro can be a function that is run by the compiler.
        let found = self.path(place, path, None, search);
        let found = found.iter().filter_map(|one| self.is(*one, What::Function));
        let found: Vec<Id> = found.collect();
        self.any_of(&found, to);
        !found.is_empty()
    }

    /// What everything in one file depends on, and the names of those that have many
    /// beside them.
    fn part(&self, file: usize) -> (Vec<(String, String)>, Vec<&'a str>) {
        let (mut edges, mut passed_on) = (Vec::new(), Vec::new());
        let known = Known::default();
        for (place, one) in self.files[file].declared.iter().enumerate() {
            let (mut to, mut is_explained) = (BTreeSet::new(), true);
            for mention in &one.mentions {
                is_explained &= self.meant((file, one), mention, &known, &mut to);
            }
            // Only an outside name says that the answer can change with a library.
            let is_outside = |name: &String| name.contains("::") && !name.contains(".rs::");
            if !is_explained && !to.iter().any(is_outside) {
                to.extend(self.used_from_outside((file, one.inner), &known));
            }
            // Nobody writes `fmt` or `drop`, and whoever has the type can run them.
            for id in self.foreign.get(&(file, place)).into_iter().flatten() {
                to.insert(self.one(*id).key.clone());
            }
            let key = match (one.what, self.owners.get(&(file, one.inner))) {
                (What::Impl, Some(Owner::Here(of))) => &self.one(*of).key,
                (What::Impl, _) => continue,
                _ => &one.key,
            };
            // By its name alone it would be itself.
            if to.contains(&one.name)
                && let Some(all) = self.methods.get(one.name.as_str())
            {
                to.remove(&one.name);
                to.extend([all[0].to_string(), format!("{}::", all[0])]);
                passed_on.push(one.name.as_str());
            }
            to.remove(key);
            to.remove(&format!("{key}::"));
            edges.extend(to.into_iter().map(|name| (key.clone(), name)));
        }
        (edges, passed_on)
    }
}

/// What everything in the Rust files of a tree depends on. A name that ends in `::` is
/// all that this one has, and no step further away.
pub(crate) fn settle(files: &HashMap<String, File>, root: Option<&Path>) -> Vec<(String, String)> {
    let tree = Tree::of(files, root);
    let parts = (0..tree.files.len())
        .into_par_iter()
        .map(|file| tree.part(file));
    let parts: Vec<_> = parts.collect();
    let (mut edges, mut shared) = (Vec::new(), BTreeSet::new());
    for (part, passed_on) in parts {
        edges.extend(part);
        shared.extend(passed_on);
    }
    // The first of many that share a name has all of them for the others.
    for name in shared {
        let all = &tree.methods[name];
        edges.extend(
            all[1..]
                .iter()
                .map(|other| (all[0].to_string(), other.to_string())),
        );
    }
    edges
}
