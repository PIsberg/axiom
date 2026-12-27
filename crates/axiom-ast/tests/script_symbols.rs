//! What a JavaScript or TypeScript file declares, above all its tests.
//!
//! A test in these languages is a call, `it('adds up', () => ...)`, and calls are
//! not declarations. So no test written for Jest, Vitest, Mocha, Playwright or
//! node:test was in the index, and every blast radius in such a project came back
//! empty. Methods were missing as well: a class was one symbol.

mod common;

use common::{indexed, kind, selected};

const CART: &str = "import { round } from './round';

export class Cart {
  items = [];

  constructor(items) {
    this.items = items;
  }

  total(tax) {
    if (tax) {
      return round(sum(this.items) * tax);
    }
    return sum(this.items);
  }

  static empty() {
    return new Cart([]);
  }

  get size() {
    return this.items.length;
  }
}

export function sum(items) {
  return items.reduce((a, b) => a + b, 0);
}
";

#[test]
fn a_test_is_the_call_that_declares_it() {
    let index = indexed(&[
        ("src/cart.js", CART),
        (
            "src/cart.test.js",
            "import { Cart, sum } from './cart';

describe('cart', () => {
  it('adds up', () => {
    expect(sum([1, 2])).toBe(3);
  });

  describe('with tax', () => {
    test(\"has a total\", async () => {
      expect(makeCart().total(2)).toBe(2);
    });
  });
});

it('starts empty :: always', () => {
  expect(Cart.empty().size).toBe(0);
});

function makeCart() {
  return new Cart([1]);
}
",
        ),
    ]);
    let test = |name: &str| format!("src/cart.test.js::{name}");
    assert_eq!(selected(&index, "sum", 1), [test("cart::adds up")]);
    assert_eq!(
        selected(&index, "Cart::total", 1),
        [test("cart::with tax::has a total")]
    );
    assert_eq!(
        selected(&index, "Cart::empty", 1),
        [test("starts empty : always")]
    );
    assert_eq!(index.total_tests_count(), 3, "{:?}", index.symbol_paths());
    // A function beside tests like these is a helper of theirs.
    assert_eq!(kind(&index, &test("makeCart")).as_deref(), Some("function"));
}

/// The spellings the runners have for the same thing.
#[test]
fn a_test_is_found_however_its_runner_spells_it() {
    let cases: &[(&str, &[&str])] = &[
        ("it.only('one', () => {});\n", &["one"]),
        ("test.concurrent.skip('one', () => {});\n", &["one"]),
        (
            "test.each([\n  [1, 2],\n  [2, 3],\n])('adds %i', (a, b) => {\n  add(a);\n});\n",
            &["adds %i"],
        ),
        (
            "it.each`\n  a | b\n  ${1} | ${2}\n`('adds $a', ({ a, b }) => {\n});\n",
            &["adds $a"],
        ),
        (
            "it(\n  'is wrapped by the formatter',\n  () => {\n    add(1);\n  },\n);\n",
            &["is wrapped by the formatter"],
        ),
        ("it(`has ${n} parts`, () => {});\n", &["has ${n} parts"]),
        (
            "test.describe('page', () => {\n  test('opens', async ({ page }) => {});\n});\n",
            &["page::opens"],
        ),
        (
            "describe(Cart.name, function () {\n  specify('works', function () {});\n});\n",
            &["Cart.name::works"],
        ),
        ("Deno.test('one', () => {});\n", &["one"]),
        (
            "it('one', () => {})\nit('two', () => {})\n",
            &["one", "two"],
        ),
        (
            "for (const n of [1, 2]) {\n  it('counts', () => {});\n}\n[1].forEach((n) => it('maps', () => {}));\n",
            &["counts", "maps"],
        ),
        // Not one of them declares a test.
        (
            "const ok = test(/x/, 'a');\nif (test('b', c)) {\n  re.test('c', d);\n}\nedit('d', () => {});\n",
            &[],
        ),
    ];
    for (source, expected) in cases {
        let index = indexed(&[("a.test.ts", source)]);
        let found: Vec<String> = index
            .test_symbol_paths()
            .into_iter()
            .map(|key| key.trim_start_matches("a.test.ts::").to_string())
            .collect();
        assert_eq!(&found, expected, "{source}");
    }
    // A file that is no test's, and says nothing of a runner.
    let index = indexed(&[("src/a.ts", "test('one', () => {});\n")]);
    assert_eq!(index.total_tests_count(), 0);
    let index = indexed(&[(
        "checks/a.ts",
        "import { test } from 'node:test';\ntest('one', () => {});\n",
    )]);
    assert_eq!(index.total_tests_count(), 1);
}

/// What a hook or the top of a file sets up is run for every test below it. The
/// call was charged to the test above, or to nothing.
#[test]
fn setup_belongs_to_each_test_it_runs_for() {
    let index = indexed(&[
        (
            "src/app.ts",
            "export function createApp() {}\nexport function connect() {}\nexport function seed() {}\nexport class Unused {}\n",
        ),
        (
            "src/app.test.ts",
            "import {
  Unused,
  createApp,
} from './app';

const app = createApp();

describe('stored', () => {
  beforeEach(() => {
    connect();
  });

  it('one', () => {
    app.get();
  });

  const row = seed();

  it('two', () => {
    app.get(row);
  });
});

it('three', () => {
  app.get();
});
",
        ),
    ]);
    let (one, two, three) = (
        "src/app.test.ts::stored::one",
        "src/app.test.ts::stored::two",
        "src/app.test.ts::three",
    );
    assert_eq!(selected(&index, "createApp", 1), [one, two, three]);
    assert_eq!(selected(&index, "connect", 1), [one, two]);
    assert_eq!(selected(&index, "seed", 1), [one, two]);
    // An import is not a use.
    assert_eq!(selected(&index, "Unused", 1), [] as [&str; 0]);
}

#[test]
fn a_method_is_a_symbol_of_its_class() {
    let source = "@Injectable()
export abstract class Store<T extends { id: string }> extends Base<{ a: number }> implements Reads, Writes {
  private readonly items: Map<string, T> = new Map();
  static #count = 0;
  handler = async (event: Event): Promise<void> => {
    this.save(event);
  };
  short = (x: number) => x + 1;

  constructor(private readonly db: Db) {
    super();
  }

  @Log({ level: 'info' })
  async save(item: T, options: { force: boolean } = { force: false }): Promise<{ ok: boolean }> {
    if (options.force) {
      flush(item);
    }
    for (const x of [1]) {
      call(x);
    }
    return { ok: true };
  }

  find(id: string): T;
  find(id: number): T;
  find(id: any): T {
    return this.items.get(id)!;
  }

  abstract close(): void;

  *walk() {
    yield 1;
  }

  #secret() {
    return 1;
  }

  get(key: string) {
    return key;
  }

  wrapped(
    first: number,
    second: number,
  ): number {
    return first + second;
  }
}
";
    let index = indexed(&[("src/store.ts", source)]);
    let methods: Vec<String> = index
        .symbol_paths()
        .into_iter()
        .filter_map(|key| {
            key.strip_prefix("src/store.ts::Store::")
                .map(str::to_string)
        })
        .collect();
    assert_eq!(
        methods,
        [
            "close",
            "constructor",
            "find",
            "get",
            "handler",
            "save",
            "secret",
            "short",
            "walk",
            "wrapped"
        ]
    );
    assert_eq!(
        index.symbol_paths().len(),
        methods.len() + 1,
        "{:?}",
        index.symbol_paths()
    );
    let mut parents = index.get_supertypes("Store");
    parents.sort();
    assert_eq!(parents, ["Base", "Reads", "Writes"]);

    // A method can be written like any other symbol, so its lines are its own.
    let lines: Vec<&str> = source.lines().collect();
    let extent = |symbol: &str| {
        let (start, end) = index.locate_source(symbol, source).expect(symbol);
        (lines[start].trim(), lines[end - 1])
    };
    assert_eq!(extent("Store::wrapped"), ("wrapped(", "  }"));
    assert_eq!(extent("Store::find"), ("find(id: any): T {", "  }"));
    assert_eq!(
        extent("Store::handler"),
        ("handler = async (event: Event): Promise<void> => {", "  };")
    );
}

/// Nobody writes the name of a constructor or calls an accessor. Whoever uses the
/// class uses them.
#[test]
fn a_constructor_is_reached_by_who_makes_the_object() {
    let index = indexed(&[
        ("src/cart.js", CART),
        (
            "src/cart.test.js",
            "it('is made', () => {\n  expect(new Cart([1]).size).toBe(1);\n});\n",
        ),
    ]);
    let js = "src/cart.test.js::is made";
    assert_eq!(selected(&index, "Cart::constructor", 1), [js]);
    assert_eq!(selected(&index, "Cart::size", 2), [js]);
}

/// A formatter wraps the parameters of a component, and older modules assign
/// their functions.
#[test]
fn a_function_is_found_however_it_is_assigned() {
    let source = "export const Button = ({
  label,
  onClick,
}: ButtonProps) => {
  return render(label);
};

const Row = React.memo(function Row(props) {
  return null;
});

const List = forwardRef<HTMLElement, Props>((props, ref) => {
  return null;
});

export const useThing = async <T,>(
  id: string,
): Promise<T> => load(id);

export const LIMIT = 3;
const settings = { a: () => 1 };

function* ids() {
  yield 1;
}

exports.legacy = function (a) {
  return a;
};
module.exports.older = (a) => a;
Cart.prototype.total = function () {
  return 0;
};
var plain = function () {};
";
    let index = indexed(&[("src/a.tsx", source)]);
    let of = |name: &str| kind(&index, &format!("src/a.tsx::{name}"));
    for function in [
        "Button", "Row", "List", "useThing", "ids", "legacy", "older", "plain",
    ] {
        assert_eq!(of(function).as_deref(), Some("function"), "{function}");
    }
    assert_eq!(of("Cart::total").as_deref(), Some("method"));
    assert_eq!(of("LIMIT").as_deref(), Some("const"));
    let button = index.get_symbol("Button").expect("Button");
    assert!(button.dependencies.iter().all(|d| d != "LIMIT"));
}

#[test]
fn a_word_in_the_path_does_not_make_a_test() {
    let one = "export function inspect(x) {\n  return x;\n}\n";
    let index = indexed(&[
        ("src/inspector.js", one),
        ("src/latest/a.ts", one),
        ("src/a.spec.tsx", one),
    ]);
    let of = |file: &str| kind(&index, &format!("{file}::inspect"));
    assert_eq!(of("src/inspector.js").as_deref(), Some("function"));
    assert_eq!(of("src/latest/a.ts").as_deref(), Some("function"));
    assert_eq!(of("src/a.spec.tsx").as_deref(), Some("test"));
}

/// Brackets in the text of a page are no brackets.
#[test]
fn text_in_jsx_does_not_unbalance_the_file() {
    let index = indexed(&[(
        "src/a.jsx",
        "export class Page extends React.Component {
  smile() {
    return <p>first class seats :) or {this.name}</p>;
  }
  after() {
    return 1;
  }
}
export function last() {
  return 1;
}
",
    )]);
    assert_eq!(
        index.symbol_paths(),
        [
            "src/a.jsx::Page",
            "src/a.jsx::Page::after",
            "src/a.jsx::Page::smile",
            "src/a.jsx::last"
        ]
    );
}

/// A title is any text, and mostly the name of what is tested. It neither hides
/// that function nor stands for it.
#[test]
fn a_title_is_not_the_name_of_a_symbol() {
    let index = indexed(&[
        (
            "src/sum.js",
            "export function sum(a, b) {\n  return a + b;\n}\nexport function mean(a) {\n  return sum(a) / 2;\n}\n",
        ),
        (
            "src/sum.test.js",
            "describe('sum', () => {\n  it('sum', () => {\n    expect(sum(1, 2)).toBe(3);\n  });\n});\nit('goes through Math.sum', () => {\n  mean(1);\n});\n",
        ),
    ]);
    let (summed, mean) = (
        "src/sum.test.js::sum::sum",
        "src/sum.test.js::goes through Math.sum",
    );
    assert_eq!(index.candidates_for("sum"), ["src/sum.js::sum"]);
    assert_eq!(selected(&index, "sum", 1), [summed]);
    assert_eq!(selected(&index, "sum", 2), [mean, summed]);
    // Asked for in full it is found, and so it is by its last title.
    assert!(index.get_symbol(mean).is_some());
    assert!(index.get_symbol("goes through Math.sum").is_some());
}

/// A handler is handed to the router and never called by name, and what is
/// imported can go by another name.
#[test]
fn a_function_is_used_where_it_is_handed_on() {
    let index = indexed(&[
        (
            "src/app.js",
            "const express = require('express');
const { list: listItems } = require('./items');

const app = express();
app.get('/items', listItems);
app.get('/health', health);

function health(req, res) {
  res.send('ok');
}

module.exports = app;
",
        ),
        (
            "src/items.js",
            "module.exports = {
  list(req, res) {
    res.json(all());
  },
  all: () => [],
};
",
        ),
        (
            "test/app.test.js",
            "const request = require('supertest');
const app = require('../src/app');

test('answers', async () => {
  await request(app).get('/items');
});
",
        ),
    ]);
    let test = "test/app.test.js::answers";
    for (symbol, depth) in [("app", 1), ("health", 2), ("src/items.js::list", 2)] {
        assert_eq!(selected(&index, symbol, depth), [test], "{symbol}");
    }
}

/// Without semicolons it takes the next line to know that a statement ended.
#[test]
fn a_statement_ends_with_its_line_when_nothing_carries_it_on() {
    let source = "const KEYS = ['a', 'b'] as const
type Key = typeof KEYS[number]
export const LIMITS = { a: 1 } as const

interface Row { name: string }
const quoted = (s: string) => `\"${s.replace(/\"/g, '\"\"')}\"`
let count = 0
count++
export function toCsv(rows: Row[]): string {
  return rows
    .map(r => quoted(r.name))
    .join(',')
}
const last =
  count
";
    let index = indexed(&[("src/a.ts", source)]);
    let names: Vec<String> = index
        .symbol_paths()
        .iter()
        .map(|key| key.replace("src/a.ts::", ""))
        .collect();
    assert_eq!(
        names,
        [
            "KEYS", "Key", "LIMITS", "Row", "count", "last", "quoted", "toCsv"
        ]
    );
}

/// What a symbol depends on outside of the tree is part of what a verdict about it
/// rests on. That is what it uses, and not all that its file imports.
#[test]
fn a_symbol_has_the_imports_it_uses() {
    let index = indexed(&[(
        "src/a.ts",
        "import './polyfill';
import { readFile } from 'node:fs';
import * as path from 'node:path';

export function load(name: string) {
  return readFile(name);
}

export function base(name: string) {
  return path.basename(name);
}
",
    )]);
    let imports = |symbol: &str| -> Vec<String> {
        let node = index.get_symbol(symbol).expect(symbol);
        let imports = node.dependencies.into_iter();
        imports.filter(|d| d.starts_with("import")).collect()
    };
    let polyfill = "import './polyfill'";
    assert_eq!(
        imports("load"),
        [polyfill, "import { readFile } from 'node:fs'"]
    );
    assert_eq!(
        imports("base"),
        [polyfill, "import * as path from 'node:path'"]
    );
}

/// A minifier writes a file as one line. What is stored for each function in it
/// must not be all of that line.
#[test]
fn a_minified_file_does_not_make_the_index_large() {
    let functions: String = (0..500)
        .map(|i| format!("function f{i}(a){{return a+{i}}}"))
        .collect();
    let index = indexed(&[("src/vendored.min.js", &functions)]);
    let nodes = index.list_symbols();
    assert_eq!(nodes.len(), 500);
    let stored: usize = nodes
        .iter()
        .map(|node| node.signature.as_deref().unwrap_or("").len())
        .sum();
    assert!(
        stored < 2 * functions.len(),
        "{stored} of {}",
        functions.len()
    );
    let hash = |name: &str| index.get_symbol(name).expect(name).hash;
    assert_ne!(hash("f1"), hash("f2"));
}

/// `const { a, b } = make()` declares each of them, and all of it makes each.
#[test]
fn everything_a_statement_makes_depends_on_what_it_uses() {
    let gate = "import { inner as key } from './key';
function make() {}
function other() {}

export const { first, [key]: second, deep: { third = other() }, ...fourth } = make(), last = 1;
export const [fifth, , sixth = 1] = other();
";
    let tests = ["first", "second", "third", "fourth", "fifth", "sixth"]
        .map(|name| format!("it('{name}', () => {{ {name}.run(); }});\n"))
        .concat();
    let tests = format!("import {{ first }} from './gate';\n{tests}");
    let index = indexed(&[("gate.js", gate), ("gate.test.js", &tests)]);
    let named = |names: &[&str]| -> Vec<String> {
        let test = |name: &&str| format!("gate.test.js::{name}");
        names.iter().map(test).collect()
    };
    assert_eq!(
        selected(&index, "gate.js::make", 2),
        named(&["first", "fourth", "second", "third"])
    );
    assert_eq!(selected(&index, "gate.js::other", 2).len(), 6);
    assert_eq!(kind(&index, "gate.js::last").as_deref(), Some("const"));
    assert_eq!(kind(&index, "gate.js::deep"), None);
    assert_eq!(kind(&index, "gate.js::key"), None);
}
