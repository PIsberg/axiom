//! What the name of a type means in a Java, Kotlin or Scala file.
//!
//! Types used to go by their last name, so a private record `Path` in one test stood for
//! `java.nio.file.Path` in every file that reads one, and nearly every symbol of a project
//! led to most of its tests (#160). A name means what the file lets it mean: what it imports,
//! what its package has, and what the types around the name declare or inherit. That takes
//! all files, so a file says what it has read, and `settle` works it out at the end of a scan.
//!
//! Where these rules leave a doubt, a name means everything that it can. A type too many
//! costs a test run, and one too few hides a test. A name that an import takes from outside
//! the tree leaves none.

use crate::AstIndex;
use crate::jvm_uses::{Given, Import, Tree, head_of};
use axiom_proto::AstNode;
use rayon::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Language {
    Java,
    Kotlin,
    Scala,
}

impl Language {
    /// What each file has without an import. The first two are what a type from outside
    /// mostly comes from.
    fn defaults(self) -> &'static [&'static str] {
        match self {
            Self::Java => &["java.lang"],
            Self::Kotlin => &[
                "kotlin",
                "java.lang",
                "kotlin.annotation",
                "kotlin.collections",
                "kotlin.comparisons",
                "kotlin.io",
                "kotlin.jvm",
                "kotlin.ranges",
                "kotlin.sequences",
                "kotlin.text",
            ],
            Self::Scala => &["java.lang", "scala", "scala.Predef"],
        }
    }
}

/// What stands in front of a name while a scan runs, where more is known than how it is
/// written. This one is a key or starts from a package: `=a.Gate.Key`.
pub(crate) const WHOLE: char = '=';
/// Only what the types around it inherit, because they declare one of that name.
pub(crate) const INHERITED: char = '^';
/// A type in whichever type, `gate.new Key()` or `gates.first().Key()`.
pub(crate) const MEMBER: char = '.';
/// What a string names: the type with that path, or any type when it is only a name, as in
/// `ROOT + "Gate"`. Whoever has it by a string calls nothing on it.
pub(crate) const STRING: char = '"';
/// An import. What a type imports from outside is something it depends on, too.
pub(crate) const IMPORT: char = '+';
/// In front of the others: a type that is carried as an annotation, as far as that can be
/// told. Whoever carries it has what it carries itself.
pub(crate) const CARRIED: char = '@';
/// In front of all others: what an annotation carries itself, `@ExtendWith(Ext.class)`. That is
/// no dependency of who mentions the annotation. A listener that asks which tests have it runs
/// no extension.
pub(crate) const BROUGHT: char = '~';

/// How many types one name can stand for. When it is more, which takes a file that somebody
/// made for it, the last name is the dependency again, and all that have it are meant.
const MOST_MEANT: usize = 100;
/// How many types the names of one file can stand for in all, each counted as often as it is
/// mentioned. Past that a name that means several is its last name again. Of 10,000 files that
/// people wrote javac's `JCTree` takes the most, 235,000.
const MOST_OF_A_FILE: usize = 1_000_000;
/// How many types above one are looked through for a type that is declared in them. Past
/// that it can be the one of that name in any type.
const MOST_ABOVE: usize = 200;
/// How many imports are tried for where a type from outside is from.
const MOST_STARS: usize = 100;
/// How many names an annotation can bring to each that carries it, and how many all of them can
/// bring in a tree. One that would bring more has them itself, and whoever mentions it is led to
/// them through it.
const MOST_BROUGHT: usize = 100;
const MOST_BROUGHT_IN_ALL: usize = 3_000_000;

/// What a file says that takes the others to be understood.
pub(crate) struct File {
    pub(crate) language: Language,
    /// Nothing for the package without a name.
    pub(crate) package: String,
    pub(crate) imports: Vec<Import>,
    /// Whether it imports a whole module, which can have any type.
    pub(crate) has_module: bool,
    /// The key of each type, and what it extends as that is written.
    pub(crate) types: Vec<(String, Vec<String>)>,
    /// What classes without a name extend, and those that a method declares. What they
    /// inherit has a name in them.
    pub(crate) local: Vec<String>,
    /// A type, or the file as the owner of functions, and what is given by it.
    pub(crate) gives: Vec<(String, Given)>,
    /// A type, and what a framework gives to it.
    pub(crate) injected: Vec<(String, String)>,
}

/// The types of a tree, and its functions that are in no type.
pub(crate) struct Types<'a> {
    pub(crate) keys: HashSet<&'a str>,
    by_name: HashMap<&'a str, Vec<&'a str>>,
    functions: HashMap<&'a str, Vec<&'a str>>,
    /// The files that have those, by what is in front of the name of a function.
    files: HashSet<&'a str>,
}

/// What each type of the tree extends that is in the tree as well.
pub(crate) type Above<'a> = HashMap<&'a str, Vec<&'a str>>;

/// The type or the package that something is in, by its key.
fn owner_of(key: &str) -> &str {
    key.rsplit_once('.').map_or("", |(owner, _)| owner)
}

fn last_of(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn is_upper(name: &str) -> bool {
    name.starts_with(char::is_uppercase)
}

fn sorted<T: Ord>(mut all: Vec<T>) -> Vec<T> {
    all.sort_unstable();
    all.dedup();
    all
}

impl<'a> Types<'a> {
    fn of(nodes: &'a HashMap<String, AstNode>) -> Self {
        let mut found = Self {
            keys: HashSet::new(),
            by_name: HashMap::new(),
            functions: HashMap::new(),
            files: HashSet::new(),
        };
        for (key, node) in nodes {
            let (owner, member) = match key.split_once("::") {
                Some((owner, member)) => (owner, Some(member)),
                None => (key.as_str(), None),
            };
            if AstIndex::is_file_keyed(owner) {
                continue;
            }
            match member {
                None => {
                    found.keys.insert(key);
                    found.by_name.entry(last_of(key)).or_default().push(key);
                }
                Some(name) if node.kind == "function" => {
                    found.files.insert(owner);
                    found.functions.entry(name).or_default().push(key);
                }
                Some(_) => {}
            }
        }
        let lists = found.by_name.values_mut();
        lists
            .chain(found.functions.values_mut())
            .for_each(|list| list.sort_unstable());
        found
    }

    pub(crate) fn named(&self, name: &str) -> &[&'a str] {
        self.by_name.get(name).map_or(&[], Vec::as_slice)
    }

    fn member(&self, of: &str, name: &str) -> Option<&'a str> {
        let key = match of {
            "" => name.to_string(),
            of => format!("{of}.{name}"),
        };
        self.keys.get(key.as_str()).copied()
    }
}

/// These types and all above them.
pub(crate) fn with_above<'a>(
    of: impl IntoIterator<Item = &'a str>,
    above: &Above<'a>,
) -> HashSet<&'a str> {
    let mut waiting: Vec<&str> = of.into_iter().collect();
    let mut all: HashSet<&str> = waiting.iter().copied().collect();
    while let Some(one) = waiting.pop() {
        for up in above.get(one).into_iter().flatten() {
            if all.insert(up) {
                waiting.push(up);
            }
        }
    }
    all
}

/// What names mean in one file.
struct Scope<'t, 'a> {
    types: &'t Types<'a>,
    above: &'t Above<'a>,
    file: &'t File,
    /// The paths that a name is imported by.
    imported: HashMap<&'t str, Vec<&'t str>>,
    /// The packages, and the types all of whose members are imported.
    stars: HashSet<&'t str>,
    /// Where a name is looked for that no import has.
    here: HashSet<&'t str>,
    /// What the types of the file inherit from. No import hides what is in those.
    inherited: HashSet<&'a str>,
    /// What was asked before, without and with `all_of_it`.
    known: [RefCell<HashMap<String, Vec<&'a str>>>; 2],
    /// What is left of `MOST_OF_A_FILE`.
    left: Cell<usize>,
}

impl<'t, 'a> Scope<'t, 'a> {
    fn of(types: &'t Types<'a>, above: &'t Above<'a>, file: &'t File) -> Self {
        let mut imported: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut stars = HashSet::new();
        for import in &file.imports {
            match &import.name {
                Some(name) => imported.entry(name).or_default().push(&import.path),
                None => {
                    stars.insert(owner_of(&import.path));
                }
            }
        }
        let mut here: HashSet<&str> = stars.clone();
        here.insert(&file.package);
        here.extend(file.language.defaults());
        if file.language == Language::Scala {
            let mut package = owner_of(&file.package);
            while !package.is_empty() {
                here.insert(package);
                package = owner_of(package);
            }
        }
        let own = file.types.iter().filter_map(|(key, _)| above.get(&**key));
        let mut scope = Self {
            types,
            above,
            file,
            imported,
            here,
            stars,
            inherited: with_above(own.flatten().copied(), above),
            known: Default::default(),
            left: Cell::new(MOST_OF_A_FILE),
        };
        let of_stars = scope.stars.iter().flat_map(|star| scope.path(star, true));
        let of_stars: Vec<&str> = of_stars.collect();
        scope.here.extend(with_above(of_stars, above));
        let local = file.local.iter().flat_map(|name| scope.meaning(name, true));
        let local: Vec<&str> = local.collect();
        scope.inherited.extend(with_above(local, above));
        scope.known = Default::default();
        scope
    }

    /// What a dependency is that a parser wrote down: the keys of types, and of functions
    /// that are in none. With `all_of_it` nothing may be left of the name, or else it can
    /// end in a constant or a method of the type that is found.
    fn meaning(&self, name: &str, all_of_it: bool) -> Vec<&'a str> {
        let known = &self.known[usize::from(all_of_it)];
        if let Some(known) = known.borrow().get(name) {
            return known.clone();
        }
        let found = self.at_most(MOST_MEANT, self.find(name, all_of_it));
        known.borrow_mut().insert(name.to_string(), found.clone());
        found
    }

    /// These types, or the last name of them when they are more.
    fn at_most(&self, most: usize, found: Vec<&'a str>) -> Vec<&'a str> {
        let mut found = sorted(found);
        if found.len() > most
            && let Some((last, _)) = found
                .iter()
                .find(|key| !key.contains("::"))
                .and_then(|key| self.types.by_name.get_key_value(last_of(key)))
        {
            found.retain(|key| key.contains("::"));
            found.push(last);
        }
        found
    }

    /// Whether there is room for `count` more.
    fn may_mean(&self, count: usize) -> bool {
        let left = self.left.get();
        self.left.set(left.saturating_sub(count));
        left >= count
    }

    fn find(&self, name: &str, all_of_it: bool) -> Vec<&'a str> {
        let is_scala = self.file.language == Language::Scala;
        let name = name.trim_start_matches([BROUGHT, CARRIED]);
        if let Some(name) = name.strip_prefix(WHOLE) {
            return self.whole(name, all_of_it);
        }
        if let Some(name) = name.strip_prefix(INHERITED) {
            let (head, rest) = head_of(name);
            return self.below(self.inherited(head).collect(), rest, all_of_it);
        }
        if let Some(name) = name.strip_prefix(MEMBER) {
            return self.in_any_type(name);
        }
        if let Some(name) = name.strip_prefix(STRING) {
            return match name.contains('.') {
                true => self.whole(name, all_of_it),
                false => self.types.named(name).to_vec(),
            };
        }
        if let Some(path) = name.strip_prefix(IMPORT) {
            let is_star = matches!(last_of(path), "*" | "_" | "given");
            let path = if is_star { owner_of(path) } else { path };
            return self.path(path, is_star || all_of_it);
        }
        let (head, rest) = head_of(name);
        if rest.is_empty() {
            return self.alone(name, all_of_it);
        }
        let mut found = Vec::new();
        if is_upper(head) || is_scala {
            found = self.below(self.alone(head, true), rest, all_of_it);
        }
        if found.is_empty() {
            found = self.path(name, all_of_it);
        }
        // `gate.Key()` makes an inner class of a value in Kotlin and Scala.
        if found.is_empty() && self.file.language != Language::Java && !is_upper(head) {
            found = self.in_any_type(last_of(name));
        }
        found
    }

    /// What a name says in the type with the key `around`, where it is in no method.
    fn within(&self, around: &str, name: &str, all_of_it: bool) -> Vec<&'a str> {
        let (head, _) = head_of(name);
        let mut of = around;
        while self.types.keys.contains(of) && self.types.member(of, head).is_none() {
            of = owner_of(of);
        }
        let mut found = Vec::new();
        if self.types.keys.contains(of) {
            found = self.meaning(&format!("{WHOLE}{of}.{name}"), all_of_it);
            if !self.inherited.is_empty() {
                found.extend(self.meaning(&format!("{INHERITED}{name}"), all_of_it));
            }
        } else {
            found.extend(self.meaning(name, all_of_it));
        }
        let most = if self.may_mean(found.len()) {
            MOST_MEANT
        } else {
            1
        };
        self.at_most(most, found)
    }

    /// What a name means that nothing stands in front of.
    fn alone(&self, name: &str, all_of_it: bool) -> Vec<&'a str> {
        let is_scala = self.file.language == Language::Scala;
        let paths = self.imported.get(name).map_or(&[][..], Vec::as_slice);
        let mut found: Vec<&str> = Vec::new();
        for path in paths {
            found.extend(self.path(path, all_of_it));
        }
        found.extend(self.inherited(name));
        // In Scala an import can be inside the only method that it is for.
        if paths.is_empty() || is_scala {
            let types = self.types.named(name).iter().copied();
            found.extend(types.filter(|key| self.is_here(owner_of(key))));
            // Java calls what is in Gate.kt and in no type there `GateKt.open()`.
            if let Some(file) = name.strip_suffix("Kt") {
                let files = self.here.iter().map(|of| format!("{of}.{file}"));
                let files = files.filter_map(|file| self.types.files.get(file.as_str()).copied());
                found.extend(files);
            }
            if self.file.language != Language::Java {
                let functions = self.functions(name).iter().copied();
                found.extend(functions.filter(|key| self.is_here(package_of(key))));
            }
        }
        let is_open = match self.file.language {
            // An import can go through a value: `import settings.Gate`.
            Language::Scala => {
                let is_short = |path: &&str| path.matches('.').count() < 2;
                found.is_empty() && (paths.is_empty() || paths.iter().any(is_short))
            }
            _ => self.file.has_module && paths.is_empty(),
        };
        if is_open {
            found.extend(self.types.named(name));
            if is_scala {
                found.extend(self.functions(name));
            }
        }
        found
    }

    fn functions(&self, name: &str) -> &'t [&'a str] {
        let functions = self.types.functions.get(name);
        functions.map_or(&[], Vec::as_slice)
    }

    /// Whether what is in this package or type has a name here without an import of its own.
    fn is_here(&self, owner: &str) -> bool {
        if self.here.contains(owner) {
            return true;
        }
        // `import model._` can be of a package that is below another one.
        let is_relative = self.file.language == Language::Scala && !self.stars.is_empty();
        is_relative
            && owner
                .match_indices('.')
                .any(|(dot, _)| self.stars.contains(&owner[dot + 1..]))
    }

    /// The types of this name that the types of the file inherit.
    fn inherited(&self, name: &str) -> impl Iterator<Item = &'a str> {
        let types = self.types.named(name).iter().copied();
        types.filter(|key| self.inherited.contains(owner_of(key)))
    }

    fn in_any_type(&self, name: &str) -> Vec<&'a str> {
        let types = self.types.named(name).iter().copied();
        types
            .filter(|key| self.types.keys.contains(owner_of(key)))
            .collect()
    }

    /// What an import means by a path. In Scala that can start from any package around.
    fn path(&self, path: &str, all_of_it: bool) -> Vec<&'a str> {
        let mut found = self.whole(path, all_of_it);
        if self.file.language != Language::Scala || !found.is_empty() {
            return found;
        }
        let mut start = path;
        while !start.is_empty() && found.is_empty() {
            let end = format!(".{start}");
            let types = self.types.named(last_of(start)).iter().copied();
            let types = types.filter(|key| key.ends_with(&end)).collect();
            found = self.below(types, &path[start.len()..], all_of_it);
            start = owner_of(start);
        }
        found
    }

    /// What has this path from its package on.
    fn whole(&self, path: &str, all_of_it: bool) -> Vec<&'a str> {
        let mut found = Vec::new();
        if !all_of_it {
            let functions = self.functions(last_of(path)).iter().copied();
            found.extend(functions.filter(|key| package_of(key) == owner_of(path)));
        }
        let mut start = path;
        while !start.is_empty() {
            if let Some(key) = self.types.keys.get(start) {
                found.extend(self.below(vec![key], &path[start.len()..], all_of_it));
                break;
            }
            if let Some(file) = start.strip_suffix("Kt")
                && let Some(file) = self.types.files.get(file)
            {
                found.push(file);
                break;
            }
            start = owner_of(start);
        }
        found
    }

    /// What `rest` means in these types: `.Key.Part` goes from one into the next.
    fn below(&self, of: Vec<&'a str>, rest: &str, all_of_it: bool) -> Vec<&'a str> {
        let mut found = of;
        for name in rest.split('.').filter(|name| !name.is_empty()) {
            let next = self.members(&found, name);
            if next.is_empty() {
                return if all_of_it { next } else { found };
            }
            found = next;
        }
        found
    }

    /// The types of this name that any of the others declare or inherit.
    fn members(&self, of: &[&'a str], name: &str) -> Vec<&'a str> {
        let mut found = Vec::new();
        if self.types.named(name).is_empty() {
            return found;
        }
        let mut waiting = of.to_vec();
        let mut seen: HashSet<&str> = of.iter().copied().collect();
        while let Some(one) = waiting.pop() {
            if let Some(key) = self.types.member(one, name) {
                found.push(key);
                continue;
            }
            for up in self.above.get(one).into_iter().flatten() {
                if seen.insert(up) {
                    waiting.push(up);
                }
            }
            if seen.len() > MOST_ABOVE {
                return self.in_any_type(name);
            }
        }
        found
    }

    /// What a type from outside the tree goes by, so that who extends it is found by who is
    /// given it. That is what is written, unless a type of the tree has the same last name:
    /// then only where it can be from tells the two apart.
    fn outside(&self, name: &str) -> Vec<String> {
        let (head, rest) = head_of(name);
        let last = last_of(name);
        if self.types.named(last).is_empty() {
            return sorted(vec![name.to_string(), last.to_string()]);
        }
        if let Some(paths) = self.imported.get(head) {
            let paths = paths.iter().take(MOST_STARS);
            let paths = paths.map(|path| format!("{path}{rest}"));
            return paths.collect();
        }
        if !rest.is_empty() {
            return vec![name.to_string()];
        }
        let stars: BTreeSet<&str> = self.stars.iter().copied().collect();
        let stars = stars.into_iter().take(MOST_STARS);
        let defaults = self.file.language.defaults().iter().copied().take(2);
        let from = stars.chain(defaults).map(|from| format!("{from}.{name}"));
        from.collect()
    }

    /// What a type extends or is given: keys, or what it is called outside.
    fn named_by(&self, around: &str, name: &str) -> Vec<String> {
        let found = self.within(around, name, true);
        if !found.is_empty() {
            return found.into_iter().map(str::to_string).collect();
        }
        // The path of a package can be long, so what these take is counted.
        let outside = self.outside(name);
        let room = outside.iter().map(|path| 1 + path.len() / 16).sum();
        match self.may_mean(room) {
            true => outside,
            false => vec![name.to_string()],
        }
    }
}

/// The package of a function that is in no type.
fn package_of(function: &str) -> &str {
    let file = function.split_once("::").map_or(function, |(file, _)| file);
    owner_of(file)
}

/// What each type extends. What one inherits can be the name of what the next one extends,
/// so it is asked until nothing is added.
fn all_above<'a>(
    types: &Types<'a>,
    files: &[(&'a String, &'a File)],
    known: &HashMap<String, Vec<String>>,
) -> Above<'a> {
    let key_of = |name: &String| types.keys.get(name.as_str()).copied();
    let known = known.iter().filter_map(|(child, parents)| {
        let parents = sorted(parents.iter().filter_map(key_of).collect());
        Some((key_of(child)?, parents)).filter(|(_, parents)| !parents.is_empty())
    });
    let mut above: Above = known.collect();
    let extends = |file: &File| file.types.iter().any(|(_, bases)| !bases.is_empty());
    let files: Vec<&File> = files.iter().map(|(_, file)| *file).collect();
    let files: Vec<&File> = files.into_iter().filter(|file| extends(file)).collect();
    // Each round finds what is named by what the last one found. Nobody writes more.
    for _ in 0..10 {
        let of_file = |file: &&File| {
            let scope = Scope::of(types, &above, file);
            let mut found: Vec<(&str, &str)> = Vec::new();
            for (key, bases) in &file.types {
                let Some(key) = key_of(key) else {
                    continue;
                };
                for base in bases {
                    let parents = scope.within(owner_of(key), base, true).into_iter();
                    found.extend(parents.filter(|up| *up != key).map(|up| (key, up)));
                }
            }
            found
        };
        let found: Vec<Vec<(&str, &str)>> = files.par_iter().map(of_file).collect();
        let mut more: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (key, up) in found.into_iter().flatten() {
            more.entry(key).or_default().push(up);
        }
        let mut is_same = true;
        for (key, ups) in more {
            let had = above.entry(key).or_default();
            let count = had.len();
            had.extend(ups);
            *had = sorted(std::mem::take(had));
            is_same &= had.len() == count;
        }
        if is_same {
            break;
        }
    }
    above
}

/// A symbol, and what the names of each file mean that declares it.
type Meant<'t, 'a> = (&'a str, Vec<&'t HashMap<&'a str, Vec<&'a str>>>);
/// What each annotation brings to whoever carries it.
pub(crate) type Brings<'a> = HashMap<&'a str, Vec<&'a str>>;

/// Whether a dependency can be an annotation that is carried. A string can be how something
/// that carries it is loaded.
pub(crate) fn is_carried(name: &str) -> bool {
    name.trim_start_matches(BROUGHT)
        .starts_with([CARRIED, STRING])
}

/// What the annotations of this tree carry themselves, with what those carry in turn. One that
/// is not in here has it all as its own dependencies.
fn brought<'a>(
    nodes: &'a HashMap<String, AstNode>,
    types: &Types<'a>,
    keys: &[Meant<'_, 'a>],
) -> Brings<'a> {
    let uses = |key: &str| nodes.get(key).map_or(&[][..], |node| &node.dependencies);
    let mut own: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (key, meaning) in keys {
        let names = uses(key).iter().filter(|name| name.starts_with(BROUGHT));
        for name in names {
            let meant = meaning.iter().filter_map(|of_file| of_file.get(&**name));
            let meant: Vec<&str> = meant.flatten().copied().collect();
            if !meant.is_empty() {
                own.entry(*key).or_default().extend(meant);
            }
        }
    }
    if own.is_empty() {
        return Brings::new();
    }
    let all_of = |of: &'a str| {
        let mut found: Vec<&str> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::from([of]);
        let mut waiting = vec![of];
        while let Some(one) = waiting.pop() {
            for name in own.get(one).into_iter().flatten().copied() {
                let is_last_name = !name.contains("::") && !types.keys.contains(name);
                if found.len() == MOST_BROUGHT || is_last_name {
                    return None;
                }
                if seen.insert(name) {
                    found.push(name);
                    waiting.push(name);
                }
            }
        }
        Some((of, found))
    };
    let all: Vec<&str> = own.keys().copied().collect();
    let mut brings: Brings = all.par_iter().filter_map(|of| all_of(of)).collect();

    // How often each is carried, and the last names that stand for more than one.
    let carried = |(key, meaning): &Meant<'_, 'a>| {
        let names = uses(key).iter().filter(|name| is_carried(name));
        let meant = names.flat_map(|name| meaning.iter().filter_map(|of| of.get(&**name)));
        let meant = meant.flatten().copied();
        let counts = |one: &&str| brings.contains_key(one) || !types.keys.contains(one);
        meant.filter(counts).collect::<Vec<&str>>()
    };
    let carried: Vec<&str> = keys.par_iter().flat_map_iter(carried).collect();
    let mut times: HashMap<&str, usize> = HashMap::new();
    for one in carried {
        *times.entry(one).or_default() += 1;
    }
    let mut left = MOST_BROUGHT_IN_ALL;
    for of in all {
        let count = times.get(of).copied().unwrap_or(0);
        let takes = brings.get(of).map_or(0, |names| names.len() * count);
        if takes > left || times.contains_key(last_of(of)) {
            brings.remove(of);
        } else {
            left -= takes;
        }
    }
    brings
}

/// What is known when all files are read.
pub(crate) struct Settled {
    /// What each symbol depends on.
    pub(crate) dependencies: Vec<(String, Vec<String>)>,
    /// The classes that are a test by their name, and are not run for themselves.
    pub(crate) only_hold_tests: Vec<String>,
    /// A type and one that it extends.
    pub(crate) extends: Vec<(String, String)>,
    /// A type and one that a framework gives to it.
    pub(crate) injected: Vec<(String, String)>,
}

/// What the names of one file mean.
struct Read<'a> {
    names: HashMap<&'a str, Vec<&'a str>>,
    gives: Vec<(&'a str, &'a Given, Vec<&'a str>)>,
    extends: Vec<(String, String)>,
    injected: Vec<(String, String)>,
}

pub(crate) fn settle<'a>(
    nodes: &'a HashMap<String, AstNode>,
    files: &'a HashMap<String, File>,
    symbols: &'a HashMap<String, Vec<String>>,
    hierarchy: &HashMap<String, Vec<String>>,
) -> Settled {
    let types = Types::of(nodes);
    let mut files: Vec<(&String, &File)> = files.iter().collect();
    files.sort_unstable_by_key(|(path, _)| *path);
    let above = all_above(&types, &files, hierarchy);
    let declared_in = |path: &String| symbols.get(path).into_iter().flatten();

    let read = |(path, file): &(&'a String, &'a File)| {
        let scope = Scope::of(&types, &above, file);
        let mut names: HashMap<&str, Vec<&str>> = HashMap::new();
        let keys = symbols.get(*path).into_iter().flatten();
        let mut has_room = true;
        for name in keys
            .filter_map(|key| nodes.get(key))
            .flat_map(|node| &node.dependencies)
            .filter(|name| !name.ends_with([':', ')']))
        {
            let means = names.entry(name);
            let means = means.or_insert_with(|| scope.meaning(name, false));
            has_room &= scope.may_mean(means.len());
        }
        if !has_room {
            for means in names.values_mut() {
                *means = scope.at_most(1, std::mem::take(means));
            }
        }
        let gives = file.gives.iter().map(|(of, given)| {
            let types = given.types.iter();
            let types = types.flat_map(|name| scope.within(of, name, false));
            (of.as_str(), given, sorted(types.collect()))
        });
        let extends = file.types.iter().flat_map(|(key, bases)| {
            let ups = bases
                .iter()
                .flat_map(|base| scope.named_by(owner_of(key), base));
            ups.map(|up| (key.clone(), up)).collect::<Vec<_>>()
        });
        let injected = file.injected.iter().flat_map(|(of, given)| {
            let given = scope.named_by(of, given).into_iter();
            given.map(|one| (of.clone(), one)).collect::<Vec<_>>()
        });
        Read {
            gives: gives.collect(),
            extends: extends.filter(|(key, up)| key != up).collect(),
            injected: injected.collect(),
            names,
        }
    };
    let read: Vec<Read> = files.par_iter().map(read).collect();

    // A class that several modules declare is one symbol, with the imports of each file.
    let mut keys: BTreeMap<&str, Vec<&HashMap<&str, Vec<&str>>>> = BTreeMap::new();
    for ((path, _), read) in files.iter().zip(&read) {
        for key in declared_in(path) {
            keys.entry(key).or_default().push(&read.names);
        }
    }
    let keys: Vec<Meant> = keys.into_iter().collect();
    let brings = brought(nodes, &types, &keys);
    let gives = read.iter().flat_map(|one| &one.gives);
    let tree = Tree::of(nodes, &types, &above, gives, brings);
    // On one thread this took longer than reading all files.
    let found = keys.par_iter().filter_map(|(key, meaning)| {
        let uses = &nodes.get(*key)?.dependencies;
        Some((key.to_string(), tree.known_names(key, uses, meaning)))
    });
    let mut kept: Vec<(String, (Vec<String>, bool))> = found.collect();

    // The first of those whose calls give too much has all that any call gives, and the
    // others have what it has.
    let ran_out = kept.iter().find(|(_, (_, is_all))| !is_all);
    if let Some(first) = ran_out.map(|(key, _)| key.clone()) {
        for (key, (names, is_all)) in &mut kept {
            if *key == first {
                let own: HashSet<String> = names.iter().cloned().collect();
                let given = tree.all_given().into_iter();
                let given = given.filter(|name| *name != first && !own.contains(*name));
                names.extend(given.map(str::to_string));
            } else if !*is_all {
                names.push(format!("{first}::"));
            }
        }
    }
    let only_hold_tests = tree.only_hold_tests();
    let dependencies = kept.into_iter().map(|(key, (names, _))| (key, names));
    let dependencies = dependencies.collect();
    let (extends, injected): (Vec<_>, Vec<_>) = read
        .into_iter()
        .map(|one| (one.extends, one.injected))
        .unzip();
    Settled {
        dependencies,
        only_hold_tests,
        extends: sorted(extends.concat()),
        injected: sorted(injected.concat()),
    }
}
