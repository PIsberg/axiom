//! Which tests of JavaScript and TypeScript can load a file.
//!
//! The graph goes by names. `describe` is a call in every test of vitest and was a function in a
//! script of Python, and through that each change in a proxy of 417 test files ran all of them. A
//! test runs nothing that it does not load, and imports say what that is. So a test is left out
//! when nothing it loads is the changed file, and it is known what it loads.
//!
//! The second half is most of what is here. A path that is put together, a package nobody
//! declares, a program that is started: a file with one of those can load anything, and so can
//! whoever loads it. For these the names decide, as they do for a file that no test is known to
//! load.

use super::{Below, Language, Loads, Reader, Unit, directory, is_script_config, last};
use crate::AstIndex;
use crate::tokens::Kind;
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap, HashSet};

/// The modules of Node that load nothing of the project.
const OF_NODE: [&str; 47] = [
    "assert",
    "async_hooks",
    "buffer",
    "child_process",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "domain",
    "events",
    "fs",
    "http",
    "http2",
    "https",
    "inspector",
    "module",
    "net",
    "os",
    "path",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "repl",
    "sea",
    "sqlite",
    "stream",
    "string_decoder",
    "sys",
    "test",
    "timers",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
    "ffi",
    "bun:test",
    "quic",
];

/// The packages that start programs or load files of the project by themselves, by the start of
/// their names.
const LOADS_BY_ITSELF: [&str; 48] = [
    "@fastify/autoload",
    "@mikro-orm/",
    "@nuxt/",
    "@parcel/",
    "@playwright/",
    "@remix-run/dev",
    "@rspack/",
    "@sveltejs/kit",
    "@testcontainers/",
    "@wdio/",
    "astro",
    "cross-spawn",
    "cypress",
    "electron",
    "esbuild",
    "execa",
    "fastify-autoload",
    "gatsby",
    "jest-worker",
    "jiti",
    "knex",
    "next",
    "nightwatch",
    "nodemon",
    "nuxt",
    "parcel",
    "piscina",
    "playwright",
    "pm2",
    "puppeteer",
    "require-all",
    "require-dir",
    "require-directory",
    "rollup",
    "selenium-webdriver",
    "shelljs",
    "testcafe",
    "testcontainers",
    "threads",
    "tinyexec",
    "tinypool",
    "ts-node",
    "tsx",
    "typeorm",
    "umzug",
    "webdriverio",
    "webpack",
    "workerpool",
];

/// What a program is started with.
const STARTS: [&str; 7] = [
    "exec",
    "execFile",
    "execFileSync",
    "execSync",
    "fork",
    "spawn",
    "spawnSync",
];

/// The programs that run nothing of the project.
const OF_THE_SYSTEM: [&str; 24] = [
    "cat", "chmod", "cp", "echo", "gh", "git", "gpg", "hostname", "icacls", "kill", "ls", "lsof",
    "mkdir", "netstat", "openssl", "ps", "rm", "sleep", "tar", "taskkill", "tasklist", "uname",
    "where", "which",
];

/// The programs that run what they are given, or what a file of the project tells them.
const RUNS_SCRIPTS: [&str; 34] = [
    "bash",
    "bun",
    "bunx",
    "cargo",
    "cmd",
    "cypress",
    "deno",
    "docker",
    "electron",
    "fish",
    "go",
    "gradle",
    "gradlew",
    "java",
    "jest",
    "just",
    "ksh",
    "make",
    "mvn",
    "mvnw",
    "node",
    "nodejs",
    "npm",
    "npx",
    "playwright",
    "pnpm",
    "powershell",
    "pwsh",
    "python",
    "python3",
    "sh",
    "tsx",
    "yarn",
    "zsh",
];

/// The files that an import can name and that run no code.
const RUNS_NOTHING: [&str; 26] = [
    "avif", "css", "csv", "eot", "gif", "graphql", "htm", "html", "ico", "jpeg", "jpg", "json",
    "less", "md", "mp3", "mp4", "pdf", "png", "sass", "scss", "svg", "txt", "webp", "woff",
    "woff2", "yaml",
];

/// What the manifests of a tree say about the names of packages.
#[derive(Default)]
pub(super) struct Packages {
    /// Those that are installed from elsewhere.
    outside: HashSet<String>,
    /// The directories of those that are in the tree.
    ours: HashMap<String, Vec<String>>,
}

impl Packages {
    pub(super) fn of(index: &AstIndex, paths: &[String]) -> Self {
        let mut found = Self::default();
        // The scan reads no JSON, so they are looked for around the scripts.
        let mut directories: BTreeSet<&str> = BTreeSet::new();
        let scripts = paths
            .iter()
            .filter(|path| Language::of(path) == Some(Language::Script));
        for path in scripts.clone() {
            let mut here = directory(path);
            while directories.insert(here) && !here.is_empty() {
                here = directory(here);
            }
        }
        let read = |here: &str, name: &str| {
            let here = [here, name].join("/");
            index.manifest(here.trim_start_matches('/'))
        };
        // What a fixture says of itself is not said of the project.
        let of_project = directories.into_par_iter();
        let of_project = of_project.filter(|here| !AstIndex::is_for_tests(&format!("{here}/a")));
        let manifests = of_project.filter_map(|here| Some((here, read(here, "package.json")?)));
        let manifests: Vec<(&str, String)> = manifests.collect();
        for (here, text) in &manifests {
            let Ok(said) = serde_json::from_str::<serde_json::Value>(text) else {
                continue;
            };
            if let Some(name) = said["name"].as_str() {
                let all = found.ours.entry(name.to_string()).or_default();
                all.push(here.to_string());
            }
            let kinds = [
                "dependencies",
                "devDependencies",
                "peerDependencies",
                "optionalDependencies",
            ];
            let all = kinds.iter().filter_map(|kind| said[kind].as_object());
            for (name, version) in all.flatten() {
                let version = version.as_str().unwrap_or("");
                let is_near = ["workspace:", "file:", "link:", "portal:"];
                if !is_near.iter().any(|start| version.starts_with(start)) {
                    found.outside.insert(name.clone());
                }
            }
        }
        let of_runner = scripts.filter(|path| is_script_config(path));
        let mut configs: Vec<String> = of_runner.filter_map(|path| index.manifest(path)).collect();
        for (here, text) in manifests {
            let more = [
                "jest.config.json",
                "jsconfig.json",
                "tsconfig.json",
                "tsconfig.base.json",
            ];
            configs.extend(more.iter().filter_map(|name| read(here, name)));
            configs.push(text);
        }
        for name in configs.iter().flat_map(|config| aliased(config)) {
            found.outside.remove(name);
        }
        found
    }
}

impl Packages {
    /// Whether the tests can be run by something that fails when a type is wrong.
    pub(super) fn check_types(&self) -> bool {
        let mut those = ["ts-jest", "ts-node", "tsd"].iter();
        those.any(|name| self.outside.contains(*name))
    }
}

/// Whether a configuration is of a runner that has the tests in a browser and no others.
pub(super) fn is_for_browsers(config: &str) -> bool {
    let name = last(config);
    name.starts_with("playwright.") || name.starts_with("cypress.")
}

/// The names in what a configuration says about aliases, and whatever else is in there.
fn aliased(config: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for key in ["alias", "moduleNameMapper", "\"paths\""] {
        let mut rest = config;
        // What was read is not read again, or a file with the word all over it is read once for
        // each of them.
        while let Some((_, after)) = rest.split_once(key) {
            let mut depth = 0_i32;
            let end = after.char_indices().find(|(_, c)| {
                depth += i32::from(matches!(c, '{' | '[' | '('))
                    - i32::from(matches!(c, '}' | ']' | ')'));
                depth < 0 || depth == 0 && matches!(c, '}' | ']' | ')')
            });
            let (here, next) = after.split_at(end.map_or(after.len(), |(end, _)| end));
            let in_name = |c: char| c.is_alphanumeric() || matches!(c, '@' | '/' | '_' | '-' | '.');
            found.extend(here.split(|c| !in_name(c)).filter(|name| !name.is_empty()));
            rest = next;
        }
    }
    found
}

/// The files that load one of some others, and the directories whose tests all do.
#[derive(Default)]
pub(crate) struct Loaders {
    units: HashSet<Unit>,
    below: HashSet<Below>,
}

impl Loaders {
    pub(super) fn has(&self, unit: Unit, file: &str) -> bool {
        self.units.contains(&unit) || !self.below.is_empty() && self.is_below(file)
    }

    fn is_below(&self, file: &str) -> bool {
        let language = Language::of(file);
        let mut below = self.below.iter();
        below.any(|(directory, of)| Some(*of) == language && super::is_below(file, directory))
    }
}

/// What is known about what the tests load.
#[derive(Default)]
pub(super) struct Modules {
    /// Who names a file in a string, or gets it in the place of another one.
    named: HashMap<Unit, Vec<Unit>>,
    /// The files with a test in them that can load anything.
    open: HashSet<Unit>,
    /// The files that a test loads, as far as that is known.
    known: HashSet<Unit>,
    /// Whether any test is in one of these languages.
    has_tests: bool,
    /// What is loaded for the tests in a browser only. Each of those can load anything.
    pub(super) for_browsers: HashSet<Unit>,
}

/// What a file can do besides what it says that it loads.
#[derive(Default)]
pub(super) struct Reach {
    /// The files that it names in a string.
    pub(super) named: BTreeSet<String>,
    /// It can load anything.
    pub(super) is_open: bool,
    /// It starts a program that somebody tells it, and it tells one that runs scripts.
    starts: bool,
    tells: bool,
    /// It can ask something that is not in the files it loads, and it has the address of a server
    /// on this machine.
    talks: bool,
    calls: bool,
    /// It is a server.
    listens: bool,
    is_test: bool,
}

impl Loads {
    /// Notes that a runner loads this before the tests of JavaScript below a directory. When it
    /// is told so in two places, that is for all below the one that both are in.
    pub(super) fn loaded_below(&mut self, unit: Unit, here: &str, of_browser: bool) {
        let is_new = !self.for_all.contains_key(&unit);
        let below = self.for_all.entry(unit);
        let (known, _) = below.or_insert_with(|| (here.to_string(), Language::Script));
        while !super::is_below(here, known) && known != here {
            *known = directory(known).to_string();
        }
        if of_browser && is_new {
            self.modules.for_browsers.insert(unit);
        } else if !of_browser {
            self.modules.for_browsers.remove(&unit);
        }
    }

    /// Everything that loads one of these files, or a file that does.
    pub(super) fn who_loads(&self, files: impl IntoIterator<Item = Unit>) -> Loaders {
        let mut found = Loaders::default();
        let mut waiting: Vec<Unit> = files.into_iter().collect();
        while let Some(unit) = waiting.pop() {
            if !found.units.insert(unit) {
                continue;
            }
            let below = self.for_all.get(&unit);
            let below = below.filter(|_| !self.modules.for_browsers.contains(&unit));
            if let Some(below) = below
                && matches!(below.1, Language::Script | Language::Python)
            {
                found.below.insert(below.clone());
            }
            waiting.extend(&self.loaders[unit as usize]);
            waiting.extend(&self.starters[unit as usize]);
            waiting.extend(self.modules.named.get(&unit).into_iter().flatten());
        }
        found
    }

    /// Whether it says something about who can run what is in this file that no test is known to
    /// load it. No test loads another language. It can start it, and then it can load anything.
    pub(crate) fn knows(&self, file: &str) -> bool {
        self.modules.has_tests
            && self.units.get(file).is_some_and(|unit| {
                Language::of(file) != Some(Language::Script) || self.modules.known.contains(unit)
            })
    }

    /// Everything that loads one of these files, however far away.
    pub(crate) fn loaders_of<'a>(&self, files: impl IntoIterator<Item = &'a String>) -> Loaders {
        let units = files.into_iter().filter_map(|file| self.units.get(file));
        self.who_loads(units.copied())
    }

    /// Whether this file is of a script that is known not to load any of what they load.
    pub(crate) fn loads_none(&self, loaders: &Loaders, file: &str) -> bool {
        Language::of(file) == Some(Language::Script)
            && self
                .units
                .get(file)
                .is_some_and(|unit| !loaders.has(*unit, file))
    }

    /// Whether a test in this file can run something of what they load.
    pub(crate) fn can_run(&self, loaders: &Loaders, file: &str) -> bool {
        let Some(unit) = self.units.get(file) else {
            return true;
        };
        Language::of(file) != Some(Language::Script)
            || loaders.has(*unit, file)
            || self.modules.open.contains(unit)
    }

    /// Notes who loads what in another way than by an import, and who can load anything.
    pub(super) fn read_modules(
        &mut self,
        paths: &[String],
        reach: Vec<(Unit, Reach)>,
        tests: HashSet<Unit>,
    ) {
        self.modules.has_tests = !tests.is_empty();
        if tests.is_empty() {
            return;
        }
        // A name can be that of many files and be in many, so they meet in a group.
        let mut groups: HashMap<&str, Unit> = HashMap::new();
        for (by, reach) in &reach {
            for name in &reach.named {
                let new = || self.group(format!("\0named {name}")).0;
                let group = *groups.entry(name).or_insert_with(new);
                self.loaders[group as usize].push(*by);
            }
        }
        for (unit, path) in (0..).zip(paths) {
            let parts = path.match_indices('/').map(|(at, _)| at + 1);
            for start in std::iter::once(0).chain(parts) {
                if let Some(group) = groups.get(&path[start..]) {
                    self.modules.named.entry(unit).or_default().push(*group);
                }
            }
        }
        self.read_mocks(paths);

        let is_script = |path: &str| Language::of(path) == Some(Language::Script);
        let source = (0..).zip(paths).filter(|(unit, path)| {
            let is_for_all = self.for_all.contains_key(unit) || is_script_config(path);
            is_script(path) && !is_for_all && !AstIndex::is_for_tests(path)
        });
        let with_source = self.who_loads(source.map(|(unit, _)| unit));
        let who = |can: fn(&Reach) -> bool| {
            let those = reach.iter().filter(|(_, reach)| can(reach));
            self.who_loads(those.map(|(unit, _)| *unit))
        };
        let open = who(|reach| reach.is_open);
        let (starts, tells) = (who(|reach| reach.starts), who(|reach| reach.tells));
        let talks = who(|reach| reach.talks);
        // In a product both are there for whoever uses it.
        let asks = who(|reach| reach.is_test && reach.talks);
        let calls = who(|reach| reach.is_test && reach.calls);
        let listens = who(|reach| reach.listens);
        let is_open = |unit: &&Unit| {
            let file = &paths[**unit as usize];
            // One that loads nothing of the project can have another way to it.
            open.has(**unit, file)
                || !with_source.units.contains(unit) && talks.has(**unit, file)
                || starts.has(**unit, file) && tells.has(**unit, file)
                || calls.has(**unit, file) && asks.has(**unit, file) && !listens.has(**unit, file)
        };
        let open: HashSet<Unit> = tests.iter().filter(is_open).copied().collect();
        self.modules.open = open;
        self.modules.known = self.loaded_from(tests);
    }

    /// Everything that one of these files loads, or the runner for them.
    fn loaded_from(&self, files: HashSet<Unit>) -> HashSet<Unit> {
        let mut loads: Vec<Vec<Unit>> = vec![Vec::new(); self.loaders.len()];
        let named = self.modules.named.iter();
        let all = (0..).zip(&self.loaders).chain((0..).zip(&self.starters));
        for (unit, by) in all.chain(named.map(|(unit, by)| (*unit, by))) {
            for by in by {
                loads[*by as usize].push(unit);
            }
        }
        let of_runner = self.for_all.iter();
        let of_runner = of_runner.filter(|(_, (_, language))| *language == Language::Script);
        let mut waiting: Vec<Unit> = files.into_iter().collect();
        waiting.extend(of_runner.map(|(unit, _)| *unit));
        let mut found = HashSet::new();
        while let Some(unit) = waiting.pop() {
            if found.insert(unit) {
                waiting.extend(&loads[unit as usize]);
            }
        }
        found
    }

    /// Jest puts `a/__mocks__/b.js` in the place of `a/b.js`, and of the package `b` when that is
    /// at the top.
    fn read_mocks(&mut self, paths: &[String]) {
        let mut mocked: HashMap<String, Vec<Unit>> = HashMap::new();
        for (unit, path) in (0..).zip(paths) {
            let is_script = Language::of(path) == Some(Language::Script);
            let path = format!("/{path}");
            let Some((before, name)) = path.split_once("/__mocks__/").filter(|_| is_script) else {
                continue;
            };
            let before = before.trim_start_matches('/');
            let (stem, _) = name.rsplit_once('.').unwrap_or((name, ""));
            let of_file = [before, stem].join("/");
            let of_file = of_file.trim_start_matches('/').to_string();
            let is_there = |ext: &&str| self.units.contains_key(&format!("{of_file}.{ext}"));
            if AstIndex::SCRIPT.iter().any(is_there) {
                mocked.entry(of_file).or_default().push(unit);
            } else {
                let below = (before.to_string(), Language::Script);
                self.for_all.entry(unit).or_insert(below);
            }
        }
        for (unit, path) in (0..).zip(paths) {
            let (stem, _) = path.rsplit_once('.').unwrap_or((path, ""));
            for mock in mocked.get(stem).into_iter().flatten() {
                self.modules.named.entry(*mock).or_default().push(unit);
            }
        }
    }
}

/// What a file says about itself besides its imports.
impl Reader<'_> {
    pub(super) fn reach(&self, content: &str, packages: &Packages) -> Reach {
        let text = self.text;
        let is_test = AstIndex::is_test_path_or_file(self.file);
        // What a runner is told in its configuration is not loaded by that.
        let is_config = is_script_config(self.file);
        let named = match is_config {
            true => BTreeSet::new(),
            false => self.named_files(),
        };
        let programs = self.programs();
        let is_open = content.contains("<reference path")
            || programs == Programs::Any
            || self.has_threads(&named)
            || is_test && self.looks_around()
            || (0..text.tokens.len()).any(|i| match text.kind(i) {
                Some(Kind::Literal) => self.names_unknown(i, packages),
                Some(Kind::Word) => self.asks_for_any(i),
                _ => false,
            });
        // What a product has the name of a shell for is mostly not to start it.
        let is_told = AstIndex::is_for_tests(self.file) || programs != Programs::None;
        let any = |is_one: &dyn Fn(usize) -> bool| (0..text.tokens.len()).any(is_one);
        Reach {
            named,
            is_open,
            starts: programs == Programs::Told,
            tells: !is_config
                && any(&|i| text.is_word(i, "execPath") || is_told && self.tells_a_runtime(i)),
            talks: !is_config && any(&|i| self.talks(i)),
            is_test: AstIndex::is_for_tests(self.file),
            calls: any(&|i| self.is_local(i)),
            listens: any(&|i| {
                let names = ["listen", "createServer", "serve"];
                text.is(i + 1, '(') && names.iter().any(|name| text.is_word(i, name))
            }),
        }
    }

    /// The files that a string names. To read one or to start it takes no import.
    fn named_files(&self) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for i in 0..self.text.tokens.len() {
            let Some(text) = self.literal(i) else {
                continue;
            };
            let name = text.trim_start_matches(['.', '/']);
            let ext = extension(name);
            let is_source = AstIndex::SOURCE_EXTS.contains(&ext) && ext != "json" && ext != "toml";
            if is_source && !name.contains(|c: char| c.is_whitespace() || c == '*') {
                found.insert(name.to_string());
            }
        }
        found
    }

    /// Whether the word at `i` loads what is only known when it runs.
    fn asks_for_any(&self, i: usize) -> bool {
        let text = self.text;
        let word = text.word(i).unwrap_or_default();
        let is_member = i > 0 && text.is(i - 1, '.');
        match word.as_str() {
            // Cypress has a name for the browser that nobody imports.
            "Bun" | "Deno" | "cy" => !is_member && text.is(i + 1, '.'),
            // `import.meta.glob` and `require.context`.
            "glob" | "globEager" => is_member && i > 1 && text.is_word(i - 2, "meta"),
            "context" => is_member && i > 1 && text.is_word(i - 2, "require"),
            // The function that it gives has the name that is looked for, or another one.
            "createRequire" => {
                text.is(i + 1, '(') && !(text.is(i - 1, '=') && text.is_word(i - 2, "require"))
            }
            "import" | "require" | "importActual" | "requireActual" | "mock" | "doMock" => {
                let is_of_runner = word != "import" && word != "require";
                if is_member != is_of_runner || is_of_runner && !self.is_of_runner(i) {
                    return false;
                }
                let open = match text.is(i + 1, '<') {
                    true => text.past_angle(i + 1).unwrap_or(i + 1),
                    false => i + 1,
                };
                let is_defined = i > 0 && text.is_word(i - 1, "function");
                // `vi.mock(import('./a'))` has an import of its own.
                let is_import = text.is_word(open + 1, "import");
                text.is(open, '(')
                    && !is_defined
                    && !is_import
                    && !text.is(open + 1, ')')
                    && self
                        .literal(open + 1)
                        .is_none_or(|text| text.contains("${"))
            }
            _ => false,
        }
    }

    /// Whether the word at `i` is a method of the runner, as in `vi.mock`.
    fn is_of_runner(&self, i: usize) -> bool {
        let runners = ["jest", "vi", "vitest"];
        i > 1 && runners.iter().any(|name| self.text.is_word(i - 2, name))
    }

    /// Whether a test looks for files where it was started, or in a directory of the tree.
    fn looks_around(&self) -> bool {
        let text = self.text;
        let is_call = |i: usize, names: &[&str]| {
            text.is(i + 1, '(') && names.iter().any(|name| text.is_word(i, name))
        };
        let mut all = 0..text.tokens.len();
        if all.clone().any(|i| is_call(i, &["cwd"])) {
            return true;
        }
        let lists = ["glob", "globSync", "globby", "readdir", "readdirSync"];
        all.clone().any(|i| is_call(i, &lists))
            && all.any(|i| {
                let name = self.literal(i).unwrap_or_default();
                let name = name.trim_start_matches("./");
                self.files
                    .tops
                    .contains(name.split('/').next().unwrap_or(""))
            })
    }

    /// Whether the string at `i` is an import of something that is not known.
    fn names_unknown(&self, i: usize, packages: &Packages) -> bool {
        let text = self.text;
        let is_mock = i > 1 && text.is(i - 1, '(') && self.is_of_runner(i - 2) && {
            let word = text.word(i - 2).unwrap_or_default();
            matches!(word.as_str(), "mock" | "doMock" | "importActual")
        };
        let is_import = self.is_import(i);
        let Some(module) = self.literal(i).filter(|_| is_import || is_mock) else {
            return false;
        };
        if !text.is(i - 1, '(') && self.is_type(i) {
            return false;
        }
        let module = module.split(['?', '!']).next().unwrap_or("");
        let found = self.files.script(module, self.file);
        if module.starts_with('.') {
            return found.is_empty() && !RUNS_NOTHING.contains(&extension(module));
        }
        let module = module.strip_prefix("node:").unwrap_or(module);
        let mut parts = module.splitn(3, '/');
        let first = parts.next().unwrap_or("");
        let name = match parts.next().filter(|_| first.starts_with('@')) {
            Some(second) => format!("{first}/{second}"),
            None => first.to_string(),
        };
        if let Some(directories) = packages.ours.get(&name) {
            // Its entry can be anywhere in it.
            return !directories.iter().any(|directory| {
                let mut files = found.iter().map(|unit| &self.files.paths[*unit as usize]);
                files.any(|file| super::is_below(file, directory))
            });
        }
        if OF_NODE.contains(&first) {
            return false;
        }
        if packages.outside.contains(&name) {
            let starts = LOADS_BY_ITSELF
                .iter()
                .any(|start| match start.ends_with('/') {
                    true => name.starts_with(start),
                    false => name == *start,
                });
            // A configuration is written with the names of a bundler.
            return starts && !is_script_config(self.file);
        }
        found.is_empty() && !RUNS_NOTHING.contains(&extension(module))
    }

    /// Whether the import before the module at `i` is only of types, which are gone when it runs.
    pub(super) fn is_type(&self, i: usize) -> bool {
        if self.files.checks_types {
            return false;
        }
        let text = self.text;
        let mut before = (0..i)
            .rev()
            .take_while(|at| !text.is(*at, ';') && text.kind(*at) != Some(Kind::Literal));
        let start = before.find(|at| text.is_word(*at, "import") || text.is_word(*at, "export"));
        start.is_some_and(|at| text.is_word(at + 1, "type") && !text.is_word(at + 2, "from"))
    }

    /// Whether the token at `i` can get something from elsewhere: a request, or any package but
    /// the runner of the tests.
    fn talks(&self, i: usize) -> bool {
        let text = self.text;
        let asks = ["EventSource", "WebSocket", "XMLHttpRequest", "fetch"];
        if asks.iter().any(|word| text.is_word(i, word)) {
            return true;
        }
        let Some(module) = self.literal(i).filter(|_| self.is_import(i)) else {
            return false;
        };
        let runners = [
            "@jest/globals",
            "bun:test",
            "chai",
            "expect",
            "jest",
            "mocha",
            "vitest",
        ];
        let module = module.strip_prefix("node:").unwrap_or(&module);
        let first = module.split('/').next().unwrap_or("");
        let of_network = ["dgram", "http", "http2", "https", "net", "tls"];
        let is_quiet = module.starts_with('.')
            || runners.contains(&module)
            || OF_NODE.contains(&first) && !of_network.contains(&first);
        !is_quiet && !self.is_type(i)
    }

    /// Whether the string at `i` is an address on this machine.
    fn is_local(&self, i: usize) -> bool {
        let text = self.literal(i).unwrap_or_default();
        ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"]
            .iter()
            .any(|host| text.contains(&format!("://{host}")))
    }

    /// Whether the string at `i` is what an `import` or a `require` loads.
    fn is_import(&self, i: usize) -> bool {
        let text = self.text;
        let is_from = i > 0 && (text.is_word(i - 1, "from") || text.is_word(i - 1, "import"));
        let is_given = i > 1 && text.is(i - 1, '(');
        is_from || is_given && (text.is_word(i - 2, "import") || text.is_word(i - 2, "require"))
    }

    /// The places where a module of Node is loaded.
    fn loads_of_node(&self, name: &str) -> Vec<usize> {
        let is_one = |i: &usize| {
            let module = self.literal(*i);
            let is_it = module.is_some_and(|m| m.strip_prefix("node:").unwrap_or(&m) == name);
            is_it && self.is_import(*i) && !self.is_type(*i)
        };
        (0..self.text.tokens.len()).filter(is_one).collect()
    }

    /// Whether it starts threads and does not say of which file.
    fn has_threads(&self, named: &BTreeSet<String>) -> bool {
        let text = self.text;
        let is_start = |i: usize| text.is_word(i, "new") && text.is_word(i + 1, "Worker");
        let is_named = || {
            let mut named = named.iter();
            named.any(|name| Language::of(name) == Some(Language::Script))
        };
        !self.loads_of_node("cluster").is_empty()
            || !self.loads_of_node("worker_threads").is_empty()
                && (0..text.tokens.len()).any(is_start)
                && !is_named()
    }

    /// What it starts with the module of Node for that.
    fn programs(&self) -> Programs {
        let text = self.text;
        let imports = self.loads_of_node("child_process");
        if imports.is_empty() {
            return Programs::None;
        }
        // The names in the import itself start nothing.
        let mut given = vec![false; text.tokens.len()];
        let mut whole: HashSet<String> = HashSet::new();
        for import in imports {
            for (here, there) in self.bound(import) {
                match there {
                    // Under another name it is not looked for.
                    Some(there) if there != here => return Programs::Any,
                    Some(_) => {}
                    None => {
                        whole.insert(here);
                    }
                }
            }
            for at in (0..import).rev() {
                given[at] = true;
                let starts = ["import", "const", "let", "var"];
                let is_end = text.is(at, ';') || text.kind(at) == Some(Kind::Literal);
                if is_end || starts.iter().any(|word| text.is_word(at, word)) {
                    break;
                }
            }
        }
        let mut found = Programs::None;
        for i in (0..text.tokens.len()).filter(|i| !given[*i]) {
            let word = text.word(i).unwrap_or_default();
            if !STARTS.contains(&word.as_str()) {
                // The module as a whole can be handed on.
                if whole.contains(&word) && !text.is(i + 1, '.') {
                    found = Programs::Told;
                }
                continue;
            }
            let of = i.checked_sub(2).filter(|_| text.is(i - 1, '.'));
            if of.is_some_and(|of| !whole.contains(&text.word(of).unwrap_or_default())) {
                continue;
            }
            let is_call = text.is(i + 1, '(');
            let program = self.literal(i + 2).filter(|_| is_call);
            match program.as_deref().map(first_word) {
                Some(name) if OF_THE_SYSTEM.contains(&name) => {}
                Some(_) => return Programs::Any,
                None if is_call && word == "fork" => return Programs::Any,
                None => found = Programs::Told,
            }
        }
        found
    }

    /// Whether the token at `i` is a program that runs scripts, where somebody is told what to
    /// start. In a list of names it is only a name.
    fn tells_a_runtime(&self, i: usize) -> bool {
        let text = self.text;
        let is_pattern = |i: usize| text.raw[text.tokens[i].start] == '/';
        let Some(told) = self.literal(i).filter(|_| !is_pattern(i)) else {
            return false;
        };
        if !RUNS_SCRIPTS.contains(&first_word(&told)) {
            return false;
        }
        let before = |mark: char| i > 0 && text.is(i - 1, mark);
        let is_property = before(':') && {
            let key = text.word(i.wrapping_sub(2)).unwrap_or_default();
            let key = key.to_lowercase();
            ["bin", "cmd", "command", "exe", "file", "program"]
                .iter()
                .any(|part| key.contains(part))
        };
        let is_given = before('=') && i > 1 && text.kind(i - 2) == Some(Kind::Word);
        told.contains(' ') || before('(') || is_given || is_property
    }
}

/// What a file starts.
#[derive(Clone, Copy, PartialEq)]
enum Programs {
    None,
    /// What it is told to, which is known where somebody tells it.
    Told,
    Any,
}

/// The program in a line for a shell, or in the path of one.
fn first_word(line: &str) -> &str {
    let name = last(line.split(' ').next().unwrap_or(""));
    name.strip_suffix(".exe").unwrap_or(name)
}

fn extension(path: &str) -> &str {
    AstIndex::extension_of(path)
}

#[cfg(test)]
mod aliases {
    use super::aliased;

    #[test]
    fn the_names_are_read_and_each_part_once() {
        let config =
            "alias: { a: './b', c: { alias: ['d'] } }, plugins: [e], \"paths\": { \"f/*\": [] }";
        let names = aliased(config);
        for name in ["a", "./b", "c", "d", "f/"] {
            assert!(names.contains(&name), "{name} in {names:?}");
        }
        assert!(!names.contains(&"e"), "{names:?}");
        // One that is never closed goes on to the end, and is not begun again on the way.
        let open = "alias a { ".repeat(1_000);
        assert!(aliased(&open).len() <= 2_000);
    }
}
