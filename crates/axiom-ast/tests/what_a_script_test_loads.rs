//! A test of JavaScript or TypeScript runs nothing that it does not load. A call goes to every
//! function of its name, also in another language, and one that is called `describe` ran every
//! test there is. Which of them can be left out is only known of a test whose imports are all
//! understood, so most of these are about the ones that load something in another way.

mod common;

use axiom_ast::AstIndex;
use common::Tree;

const NONE: [&str; 0] = [];

fn reaching(index: &AstIndex, symbol: &str) -> Vec<String> {
    index.tests_reaching([symbol]).into_iter().collect()
}

/// An index and its tree, which is looked into for the manifests and for what tests read.
struct Indexed(AstIndex, #[allow(dead_code)] Tree);

impl std::ops::Deref for Indexed {
    type Target = AstIndex;

    fn deref(&self) -> &AstIndex {
        &self.0
    }
}

/// Two modules with a function of the same name, each with a test, and what is added to them.
fn with(more: &[(&str, &str)]) -> Indexed {
    let mut files = vec![
        ("package.json", r#"{"devDependencies": {"vitest": "4"}}"#),
        ("src/a.ts", "export function load() {\n  return 1;\n}\n"),
        ("src/b.ts", "export function load() {\n  return 2;\n}\n"),
        (
            "test/a.test.ts",
            "import { test } from 'vitest';\nimport { load } from '../src/a';\ntest('a', () => {\n  load();\n});\n",
        ),
    ];
    files.retain(|(path, _)| more.iter().all(|(other, _)| other != path));
    files.extend(more);
    let tree = Tree::of(&files);
    Indexed(tree.scan(), tree)
}

/// The test of b, with these lines at its top.
fn test_of_b(top: &str) -> String {
    format!("{top}\nimport {{ load }} from '../src/b';\ntest('b', () => {{\n  load();\n}});\n")
}

/// The tests that a change of `src/a.ts` runs when the test of b starts like this.
fn for_a(top: &str, more: &[(&str, &str)]) -> Vec<String> {
    let test = test_of_b(top);
    let mut files = vec![("test/b.test.ts", test.as_str())];
    files.extend(more);
    reaching(&with(&files), "src/a.ts::load")
}

const A: &str = "test/a.test.ts::a";
const B: &str = "test/b.test.ts::b";

#[test]
fn a_test_is_not_run_for_a_module_that_it_does_not_load() {
    for top in [
        "",
        "import { join } from 'node:path';",
        "import { vi } from 'vitest';\nvi.mock('../src/c');",
        "import type { Gone } from '../dist/gone';",
        "import data from './data.json';\nimport '../src/look.css';",
        "const late = () => import('../src/c');",
        "import type { C } from '../src/d';\nexport type { D } from '../src/d';",
        "const parts = name.split('.').concat('..', './');",
        "const seen = redact('http://localhost:3000/a');",
        "const found = /a/.exec('b');",
    ] {
        let all = "import './a';\n";
        let more = [
            ("src/c.ts", "export const c = 1;\n"),
            ("src/d.ts", all),
            ("src/index.ts", all),
            ("test/index.ts", all),
        ];
        assert_eq!(for_a(top, &more), [A], "{top}");
    }
}

#[test]
fn a_test_is_run_for_all_that_it_loads_however_far_away() {
    for (top, c) in [
        ("import '../src/c';", "import './a';\n"),
        ("import '../src/c';", "export * from './a.js';\n"),
        ("import '../src/c';", "const later = () => import('./a');\n"),
        (
            "import { vi } from 'vitest';\nvi.mock('../src/c');",
            "import './a';\n",
        ),
        ("import '@/c';", "import './a';\n"),
        (
            "import '../src/c';",
            "new Worker(new URL('./a.ts', import.meta.url));\n",
        ),
        ("import '../src/c';", "readFileSync('src/a.ts');\n"),
        (
            "import '../src/c';",
            "readFileSync(join(root, 'src', 'a.ts'));\n",
        ),
    ] {
        assert_eq!(for_a(top, &[("src/c.ts", c)]), [A, B], "{top} {c}");
    }
}

/// `ts-jest` fails a test whose types are wrong, and then an import of types can be what does it.
#[test]
fn a_runner_that_checks_the_types() {
    let more = [
        ("package.json", r#"{"devDependencies": {"ts-jest": "29"}}"#),
        ("src/c.ts", "import type { D } from './a';\n"),
    ];
    for top in ["import type { C } from '../src/c';", "import '../src/c';"] {
        assert_eq!(for_a(top, &more), [A, B], "{top}");
        assert_eq!(for_a(top, &more[1..]), [A], "{top}");
    }
}

/// These can load anything, so the names decide as they did.
#[test]
fn a_test_that_can_load_more_than_it_says_is_not_left_out() {
    for top in [
        "const all = await import(name);",
        "const all = await import(`../src/${name}.ts`);",
        "const all = require(name);",
        "const all = import.meta.glob('../src/*.ts');",
        "const all = require.context('../src');",
        "import { createRequire } from 'node:module';\nconst load2 = createRequire(import.meta.url);",
        "import { all } from '../dist/index.js';",
        "import { all } from '@/generated/all';",
        "import View from '../src/View.vue';",
        "import { all } from 'a-package-that-nobody-declares';",
        "import { exec } from 'node:child_process';\nexec('npm start');",
        "import { execFile } from 'child_process';\nconst run = promisify(execFile);\nrun(process.execPath);",
        "import * as cp from 'child_process';\ncp.spawn(process.execPath, args);",
        "import { execFile } from 'child_process';\nconst run = (file) => execFile(file);\nrun('node', args);",
        "import { execFile } from 'child_process';\nconst how = { command: 'npx', args };\nexecFile(how.command);",
        "import { execSync } from 'child_process';\nconst line = 'npm run all';\nexecSync(line);",
        "import { Worker } from 'node:worker_threads';\nnew Worker(file);",
        "cy.visit('/');",
        "import { test } from '@playwright/test';",
        "const files = readdirSync(process.cwd());",
        "const files = readdirSync('src');",
        "/// <reference path=\"../src/a.ts\" />",
    ] {
        assert_eq!(for_a(top, &[]), [A, B], "{top}");
        // The same a step further away.
        let c = [("src/c.ts", top.replace("../", "./"))];
        let c = [(c[0].0, c[0].1.as_str())];
        if !top.contains("readdir") {
            assert_eq!(for_a("import '../src/c';", &c), [A, B], "{top}");
        }
    }
}

/// Nor is every program one of the tree, a thread of a file with a name, or a directory that is
/// listed.
#[test]
fn a_test_that_starts_git_loads_what_it_says() {
    for top in [
        "import { execFileSync } from 'child_process';\nexecFileSync(tool('netsh'), args);\nconst shells = ['bash'];",
        "import { spawn } from 'child_process';\nconst start = (how = spawn) => how(file);",
        "import { Worker } from 'worker_threads';\nconst at = new URL('../src/b.ts', import.meta.url);\nnew Worker(at);",
        "const files = readdirSync(temporary);",
        "import { vi } from 'vitest';\nconst { execSync } = vi.hoisted(() => ({ execSync: vi.fn() }));\nvi.mock('node:child_process', () => ({ execSync }));",
        "import { execFileSync } from 'node:child_process';\nexecFileSync('git', ['init']);",
        "import * as cp from 'node:child_process';\ncp.execSync('git status');\n/a/.exec(b);",
        "import type { ChildProcess } from 'node:child_process';",
    ] {
        assert_eq!(for_a(top, &[]), [A], "{top}");
    }
}

/// The product can have the name of a shell in what it looks for. That tells nobody to start it.
#[test]
fn a_command_that_the_product_looks_for() {
    let starts = "import { execFileSync } from 'child_process';\nexecFileSync(tool);\n";
    let looks = "const bad = [/bash -c/, 'bash -c'];\nif (language === 'python') {}\n";
    let more = [("src/c.ts", starts), ("src/d.ts", looks)];
    let top = "import '../src/c';\nimport '../src/d';";
    assert_eq!(for_a(top, &more), [A]);
    // It does in a test, and where the product starts itself again.
    let told = format!("{top}\nrun('bash -c all');");
    assert_eq!(for_a(&told, &more), [A, B]);
    let more = [more[0], ("src/d.ts", "again(process.execPath);\n")];
    assert_eq!(for_a(top, &more), [A, B]);
}

/// A server that somebody else started is of the project, whatever a test takes from it.
#[test]
fn a_test_that_calls_a_server() {
    let call = "const answer = await fetch('http://localhost:3000/a');";
    assert_eq!(for_a(call, &[]), [A, B]);
    // Here it is in what the test loads.
    let more = [("src/c.ts", "export const start = () => app.listen(3000);\n")];
    let top = format!("import '../src/c';\n{call}");
    assert_eq!(for_a(&top, &more), [A]);
}

/// One that loads nothing of the project reaches it in some other way, over HTTP for one.
#[test]
fn a_test_that_loads_none_of_the_project_is_not_left_out() {
    let quiet = "import { readFileSync } from 'node:fs';\ntest('quiet', () => {\n  load(readFileSync(file));\n});\n";
    assert_eq!(
        reaching(&with(&[("test/quiet.test.ts", quiet)]), "src/a.ts::load"),
        [A]
    );
    let index = with(&[
        ("test/client.ts", "export const get = (at) => fetch(at);\n"),
        (
            "test/far.test.ts",
            "import { get } from './client';\ntest('far', () => {\n  load(get);\n});\n",
        ),
    ]);
    assert_eq!(
        reaching(&index, "src/a.ts::load"),
        [A, "test/far.test.ts::far"]
    );
}

/// What the runner loads before the tests is loaded by all of them.
#[test]
fn what_a_runner_is_told_to_load() {
    let config = "export default {\n  resolve: { alias: { fancy: './src/a.ts' } },\n  test: { setupFiles: ['./test/setup.ts'] },\n};\n";
    let set_up = [
        ("vitest.config.ts", config),
        ("test/setup.ts", "import '../src/c';\n"),
        ("src/c.ts", "export function load() {\n  return 3;\n}\n"),
    ];
    let test = test_of_b("");
    let mut files = vec![("test/b.test.ts", test.as_str())];
    files.extend(set_up);
    assert_eq!(reaching(&with(&files), "src/c.ts::load"), [A, B]);
    // One that two packages are told to load is loaded for both.
    let config = "export default { test: { setupFiles: ['../shared/setup.ts'] } };\n";
    let index = with(&[
        ("one/vitest.config.ts", config),
        ("two/vitest.config.ts", config),
        ("shared/setup.ts", "import '../src/c';\n"),
        set_up[2],
        ("one/b.test.ts", &test),
        ("two/b.test.ts", &test),
    ]);
    let both = ["one/b.test.ts::b", A, "two/b.test.ts::b"];
    assert_eq!(reaching(&index, "src/c.ts::load"), both);
    // What it is told to leave out is not loaded.
    let config = "import { defineConfig } from 'vitest/config';\nexport default defineConfig({ test: { exclude: ['src/a.ts'] } });\n";
    assert_eq!(for_a("", &[("vitest.config.ts", config)]), [A]);
    // And when that can load anything, any test can.
    files[2].1 = "await import(name);\nimport '../src/c';\n";
    assert_eq!(reaching(&with(&files), "src/a.ts::load"), [A, B]);
}

/// Playwright runs its own tests, and those start a browser. What it loads before them is not
/// loaded for the others.
#[test]
fn what_the_runner_for_a_browser_loads() {
    let config = "export default { globalSetup: './e2e/setup.ts' };\n";
    let more = [
        ("playwright.config.ts", config),
        ("e2e/setup.ts", "import '../src/a';\nawait import(name);\n"),
    ];
    assert_eq!(for_a("", &more), [A]);
    let more = [("vitest.config.ts", config), more[1]];
    assert_eq!(for_a("", &more), [A, B]);
}

/// An alias can put a file of the tree in the place of a package that is declared.
#[test]
fn what_stands_in_for_a_package() {
    let package = r#"{"devDependencies": {"vitest": "4", "fancy": "1"}}"#;
    let config = "export default { resolve: { alias: { fancy: './src/a.ts' } } };\n";
    let top = "import 'fancy';";
    let more = [("package.json", package), ("vitest.config.ts", config)];
    assert_eq!(for_a(top, &more), [A, B]);
    let mapped = r#"{"devDependencies": {"fancy": "1"}, "jest": {"moduleNameMapper": {"^fancy$": "<rootDir>/src/a.ts"}}}"#;
    assert_eq!(for_a(top, &[("package.json", mapped)]), [A, B]);
    assert_eq!(for_a(top, &[("package.json", package)]), [A]);
    // Jest takes what is in `__mocks__` without being told where.
    let mock = ("src/__mocks__/c.ts", "import '../a';\n");
    let c = ("src/c.ts", "export const c = 1;\n");
    assert_eq!(for_a("jest.mock('../src/c');", &[mock, c]), [A, B]);
    let mock = ("__mocks__/fancy.ts", "import '../src/a';\n");
    assert_eq!(for_a(top, &[mock, ("package.json", package)]), [A, B]);
}

/// A package of the workspace is known by its name, and its entry can be anywhere in it.
#[test]
fn a_package_of_the_workspace() {
    let root = r#"{"workspaces": ["packages/*"], "dependencies": {"@x/core": "*"}}"#;
    let core = ("packages/core/package.json", r#"{"name": "@x/core"}"#);
    let entry = "import '../../../src/a';\n";
    let top = "import '@x/core';";
    let known = ("packages/core/src/index.ts", entry);
    assert_eq!(for_a(top, &[("package.json", root), core, known]), [A, B]);
    // Nothing says here that this is the entry, and another file has the name.
    let other = ("packages/core/lib/entry.ts", entry);
    let same = ("src/core.ts", "export const core = 1;\n");
    let all = [("package.json", root), core, other, same];
    assert_eq!(for_a(top, &all), [A, B]);
    // One that is taken from a directory outside.
    let link = r#"{"dependencies": {"fancy": "file:../fancy"}}"#;
    assert_eq!(for_a("import 'fancy';", &[("package.json", link)]), [A, B]);
}

/// `describe` in a script of Python has the name of what every test calls.
#[test]
fn code_in_another_language_is_not_what_a_script_calls() {
    let python = "def test(a):\n    return 1\n";
    let top = "import { load as other } from '../src/a';";
    let index = with(&[
        ("tools/chart.py", python),
        ("test/b.test.ts", &test_of_b(top)),
    ]);
    assert_eq!(reaching(&index, "tools/chart.py::test"), NONE);
    // A test that starts programs can run it.
    let starts = test_of_b("import { spawn } from 'child_process';\nspawn('python3', [file]);");
    let index = with(&[("tools/chart.py", python), ("test/b.test.ts", &starts)]);
    assert_eq!(reaching(&index, "tools/chart.py::test"), [B]);
    // And one that names its file reads it.
    let reads = test_of_b("const text = readFileSync('tools/chart.py');");
    let index = with(&[("tools/chart.py", python), ("test/b.test.ts", &reads)]);
    assert_eq!(reaching(&index, "tools/chart.py::test"), [B]);
}

/// A test of another language can talk to a server that is written in this one.
#[test]
fn a_test_in_another_language_goes_by_the_names() {
    let python = "from client import load\n\ndef test_c():\n    load()\n";
    let index = with(&[("tests/test_c.py", python)]);
    assert_eq!(
        reaching(&index, "src/a.ts::load"),
        [A, "tests/test_c.py::test_c"]
    );
}

/// What no test is known to load is loaded in a way that was not understood, or not at all.
#[test]
fn a_module_that_no_test_loads_goes_by_the_names() {
    let index = with(&[("src/lone.ts", "export function load() {\n  return 3;\n}\n")]);
    assert_eq!(reaching(&index, "src/lone.ts::load"), [A]);
}

/// Of several symbols each has its own tests, and one without any is told.
#[test]
fn several_symbols_and_the_ones_without_a_test() {
    let test = test_of_b("");
    let b = ("test/b.test.ts", test.as_str());
    let c = ("src/c.ts", "export function other() {\n  return 3;\n}\n");
    let index = with(&[b, c]);
    let tests = index.tests_reaching(["src/a.ts::load", "src/c.ts::other"]);
    assert_eq!(Vec::from_iter(tests), [A]);
    let both = index.tests_reaching(["src/a.ts::load", "src/b.ts::load"]);
    assert_eq!(Vec::from_iter(both), [A, B]);
    // Its name is called, and only by a test that does not load it.
    let used = test_of_b("import '../src/c';").replace("  load();", "  noop();");
    let user = test_of_b("").replace("  load();", "  other();");
    let more = [
        c,
        ("test/b.test.ts", used.as_str()),
        ("test/d.test.ts", user.as_str()),
    ];
    let untested = with(&more).untested(&["src/c.ts::other"]).len();
    assert_eq!(untested, 1);
}

/// A test that asks where it is reads files that it puts the paths of together, and is run for
/// every change. That goes for the tests that load what asks, and not for all by a name.
#[test]
fn a_test_that_reads_the_tree() {
    let root = "import { load } from '../src/b';\nconst test_root = import.meta.dirname;\ntest('b', () => {\n  load(test_root);\n});\n";
    let helper = "export function load() {\n  return __dirname;\n}\n";
    let user = "import { load } from './where';\ntest('c', () => {\n  load();\n});\n";
    let index = with(&[
        ("test/b.test.ts", root),
        ("test/where.ts", helper),
        ("test/c.test.ts", user),
    ]);
    let tests = index.tests_to_run(["src/a.ts::load"], &[]);
    assert_eq!(Vec::from_iter(tests), [A, B, "test/c.test.ts::c"]);
    let tests = index.tests_to_run([], &[]);
    assert_eq!(Vec::from_iter(tests), [B, "test/c.test.ts::c"]);
}
