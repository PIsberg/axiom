//! Two agents whose changes do not touch the same lines, and do not fit together either.
//!
//! One renames a variable and the other uses it on a line of its own. One gives a function
//! another parameter, or deletes it, and the other calls it as it was. The merge of lines saw
//! nothing wrong in any of these: both agents were told `WRITTEN`, and what they left did not
//! compile. Measured on 2026-12-29 with a server for each agent, in six cases of six.
//!
//! Inside of one symbol the second change is refused, as one to the same lines is. Across
//! symbols nothing is refused, since the one who changes a function often means to change its
//! callers next. Each agent is told once what concerns it: the one who changed something, who
//! uses it, and the others, that what they use is not what it was.

use axiom_ast::AstIndex;
use axiom_core::AxiomMcpServer;
use axiom_core::mcp::JsonRpcRequest;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Workspace(PathBuf);

impl Workspace {
    fn with(files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("axiom-clash-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let workspace = Self(root);
        for (name, text) in files {
            let path = workspace.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let index = AstIndex::new();
        index.scan_directory(&workspace.0).unwrap();
        index.save_to_disk(&workspace.index()).unwrap();
        workspace
    }

    fn index(&self) -> PathBuf {
        self.0.join(".axiom").join("index.json")
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    /// What an editor does, that knows nothing of axiom.
    fn edit(&self, name: &str, from: &str, to: &str) {
        let text = self.read(name);
        assert!(text.contains(from), "{text}");
        std::fs::write(self.0.join(name), text.replace(from, to)).unwrap();
    }

    /// An agent with a server of its own, which has asked something already.
    fn agent(&self, name: &'static str) -> Agent {
        let server = AxiomMcpServer::with_index(Some(&self.index())).unwrap();
        let agent = Agent { server, name };
        agent.ask();
        agent
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Agent {
    server: AxiomMcpServer,
    name: &'static str,
}

impl Agent {
    fn call(&self, tool: &str, args: Value) -> Value {
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/call".into(),
            params: Some(json!({ "name": tool, "arguments": args })),
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let result = rt.block_on(self.server.handle_request(req)).result.unwrap();
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// Some question that has nothing to do with the rest.
    fn ask(&self) -> Value {
        self.call("axiom_search_regex", json!({ "query": "nothing has this" }))
    }

    fn text(&self, symbol: &str) -> String {
        let args = json!({ "symbol_path": symbol, "with_attributes": true });
        let answer = self.call("axiom_query_symbol", args);
        let text = answer["source_text"].as_str();
        text.unwrap_or_else(|| panic!("{answer}")).to_string()
    }

    fn change(&self, mut args: Value) -> Value {
        args["write_source"] = json!(true);
        args["with_attributes"] = json!(args.get("edit").is_none());
        args["agent_identity"] = json!(self.name);
        self.call("axiom_apply_mutation", args)
    }

    fn write(&self, symbol: &str, base: &str, content: &str) -> Value {
        self.change(json!({ "symbol_path": symbol, "base_content": base, "content": content }))
    }

    /// Read a symbol and write it with one thing replaced.
    fn replace(&self, symbol: &str, from: &str, to: &str) -> Value {
        let base = self.text(symbol);
        assert!(base.contains(from), "{base}");
        let answer = self.write(symbol, &base, &base.replace(from, to));
        assert_eq!(answer["status"], "WRITTEN", "{answer}");
        answer
    }

    fn delete(&self, symbol: &str) -> Value {
        let base = self.text(symbol);
        let args = json!({ "symbol_path": symbol, "edit": "delete", "base_content": base });
        let answer = self.change(args);
        assert_eq!(answer["status"], "DELETED", "{answer}");
        answer
    }

    fn add(&self, after: &str, content: &str) -> Value {
        let args = json!({ "symbol_path": after, "edit": "insert_after", "content": content });
        let answer = self.change(args);
        assert_eq!(answer["status"], "WRITTEN", "{answer}");
        answer
    }
}

/// What an answer says about these: each symbol with what it is now and who uses it.
fn said(answer: &Value, about: &str) -> Vec<(String, Value, Vec<String>)> {
    let declarations = answer[about]["declarations"].as_array();
    let text = |value: &Value| value.as_str().unwrap().to_string();
    let one = |found: &Value| {
        let used_in = found["used_in"].as_array().unwrap();
        (
            text(&found["symbol"]),
            found["now"].clone(),
            used_in.iter().map(text).collect(),
        )
    };
    declarations.into_iter().flatten().map(one).collect()
}

const OTHERS: &str = "others_changed";
const USED: &str = "used_elsewhere";

fn assert_quiet(answer: &Value) {
    for about in [OTHERS, USED] {
        assert!(answer.get(about).is_none(), "{about} in {answer}");
    }
}

const SUM: &str = "pub fn sum(all: &[u32]) -> u32 {\n    let mut total = 0;\n    for one in all {\n        total += one;\n    }\n    let _steps = all.len();\n    let _more = 1;\n    0\n}\n";

/// The variable has another name in the one change, and the other has a new line with the
/// old name. Whoever comes second is refused, and told which name it is about.
#[test]
fn a_name_that_the_other_change_replaced_is_a_conflict() {
    for renamer_first in [true, false] {
        let ws = Workspace::with(&[("src/lib.rs", SUM)]);
        let (first, second) = (ws.agent("first"), ws.agent("second"));
        let base = first.text("sum");
        let renamed = base.replace("total", "result");
        let uses = base.replace("let _more = 1;", "let _more = total + 1;");
        let (one, two) = if renamer_first {
            (&renamed, &uses)
        } else {
            (&uses, &renamed)
        };

        let answer = first.write("sum", &base, one);
        assert_eq!(answer["status"], "WRITTEN", "{answer}");
        let before = ws.read("src/lib.rs");
        let answer = second.write("sum", &base, two);

        assert_eq!(answer["status"], "CONFLICT", "{answer}");
        assert!(
            answer["error"].as_str().unwrap().contains("`total`"),
            "{answer}"
        );
        assert_eq!(answer["current_content"], json!(*one), "{answer}");
        assert_eq!(ws.read("src/lib.rs"), before);

        // Having seen what is there, it writes what it means, whatever that is.
        let answer = second.write("sum", one, &one.replace("_steps", "_count"));
        assert_eq!(answer["status"], "WRITTEN", "{answer}");
    }
}

/// Both add a variable of the same name to one function.
#[test]
fn a_variable_that_both_add_is_a_conflict() {
    let run = "export function run(x) {\n  const a = 1;\n\n  step(a);\n\n  return a + x;\n}\n";
    let ws = Workspace::with(&[("run.js", run)]);
    let (first, second) = (ws.agent("first"), ws.agent("second"));
    let base = first.text("run");
    let one = base.replace("const a = 1;", "const a = 1;\n  const more = 3;");
    let answer = first.write("run", &base, &one);
    assert_eq!(answer["status"], "WRITTEN", "{answer}");
    let before = ws.read("run.js");

    let two = base.replace(
        "  return a + x;",
        "  const more = x * 2;\n  return a + more;",
    );
    let answer = second.write("run", &base, &two);
    assert_eq!(answer["status"], "CONFLICT", "{answer}");
    assert!(
        answer["error"].as_str().unwrap().contains("`more`"),
        "{answer}"
    );
    assert_eq!(answer["current_content"], json!(one), "{answer}");
    assert_eq!(ws.read("run.js"), before);
}

/// Both add a function of the same name to one file. The second is not written, and it is no
/// overload to whoever sent it.
#[test]
fn a_function_that_both_add_is_refused_with_what_to_do() {
    let ws = Workspace::with(&[(
        "m.py",
        "def one():\n    return 1\n\n\ndef two():\n    return 2\n",
    )]);
    let (first, second) = (ws.agent("first"), ws.agent("second"));
    let (one, two) = (first.text("one"), second.text("two"));
    let with = |by: u32, rest: &str| format!("def fix(n):\n    return n * {by}\n\n\n{rest}");
    let answer = first.write("one", &one, &with(1, &one));
    assert_eq!(answer["status"], "WRITTEN", "{answer}");
    let before = ws.read("m.py");

    let answer = second.write("two", &two, &with(100, &two));
    let error = answer["error"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));
    assert!(
        error.contains("m.py::fix") && error.contains("somebody else"),
        "{error}"
    );
    assert_eq!(ws.read("m.py"), before);
}

/// Both wait for a third, which has the workspace, and have looked at it before that. The one
/// that comes second knows what the first did, as if it had come later.
#[test]
fn a_write_that_had_to_wait_knows_what_was_written_meanwhile() {
    for _ in 0..3 {
        let ws = Workspace::with(&[
            ("src/lib.rs", "mod a;\nmod b;\n"),
            ("src/a.rs", "pub fn open(by: u32) -> u32 {\n    by\n}\n"),
            (
                "src/b.rs",
                "use crate::a::open;\n\npub fn uses() -> u32 {\n    0\n}\n",
            ),
        ]);
        let (one, two) = (ws.agent("one"), ws.agent("two"));
        let lock = axiom_ast::IndexLock::acquire(&ws.0.join(".axiom/source_writes")).unwrap();
        let (changed, called) = std::thread::scope(|scope| {
            let changed = scope.spawn(|| one.replace("open", "by: u32", "by: u32, twice: bool"));
            let called = scope.spawn(|| two.replace("uses", "    0", "    open(1)"));
            std::thread::sleep(std::time::Duration::from_millis(500));
            drop(lock);
            (changed.join().unwrap(), called.join().unwrap())
        });
        let told = [
            said(&changed, "used_elsewhere"),
            said(&called, "others_changed"),
        ];
        let told = told.into_iter().flatten().collect::<Vec<_>>();
        assert_eq!(told.len(), 1, "{changed}\n{called}");
        assert_eq!(told[0].2, ["src/b.rs::uses"], "{changed}\n{called}");
    }
}

/// An agent goes on from what it believes is in the file, which after a merge is not what it
/// sent.
#[test]
fn a_merge_says_what_the_symbol_reads_like_now() {
    let ws = Workspace::with(&[("src/lib.rs", SUM)]);
    let (first, second) = (ws.agent("first"), ws.agent("second"));
    let base = first.text("sum");
    let answer = first.write("sum", &base, &base.replace("total = 0", "total = 5"));
    assert!(answer.get("merged_content").is_none(), "{answer}");
    let answer = second.write("sum", &base, &base.replace("_more = 1", "_more = 7"));
    assert_eq!(answer["merged_with_changes_since_read"], true, "{answer}");
    let merged = answer["merged_content"].as_str().unwrap();
    assert!(merged.contains("total = 5") && merged.contains("_more = 7"));
    assert_eq!(merged, second.text("sum"));
}

/// In each language: two files, the function in the first with another parameter, the one in
/// the second that is changed to call it, and its key.
struct Pair {
    files: [(&'static str, &'static str); 2],
    function: &'static str,
    old: &'static str,
    new: &'static str,
    now: &'static str,
    caller: &'static str,
    call: &'static str,
}

const PAIRS: &[Pair] = &[
    Pair {
        files: [
            (
                "src/gate.rs",
                "/// Opens.\npub fn gate(by: u32) -> u32 {\n    by\n}\n",
            ),
            (
                "src/user.rs",
                "use crate::gate::gate;\npub fn user() -> u32 {\n    0\n}\n",
            ),
        ],
        function: "src/gate.rs::gate",
        old: "by: u32)",
        new: "by: u32, more: u32)",
        now: "pub fn gate(by: u32, more: u32) -> u32",
        caller: "src/user.rs::user",
        call: "gate(0)",
    },
    Pair {
        files: [
            ("gate.py", "def gate(by):\n    return by\n"),
            (
                "user.py",
                "from gate import gate\n\ndef user():\n    return 0\n",
            ),
        ],
        function: "gate.py::gate",
        old: "gate(by)",
        new: "gate(by, more)",
        now: "def gate(by, more)",
        caller: "user.py::user",
        call: "gate(0)",
    },
    Pair {
        files: [
            (
                "gate.ts",
                "export function gate(by: number) {\n  return by;\n}\n",
            ),
            (
                "user.ts",
                "import { gate } from './gate';\nexport function user() {\n  return 0;\n}\n",
            ),
        ],
        function: "gate.ts::gate",
        old: "by: number)",
        new: "by: number, more: number)",
        now: "export function gate(by: number, more: number)",
        caller: "user.ts::user",
        call: "gate(0)",
    },
    Pair {
        files: [
            (
                "d/Gate.java",
                "package d;\npublic class Gate {\n    static int gate(int by) {\n        return by;\n    }\n}\n",
            ),
            (
                "d/User.java",
                "package d;\npublic class User {\n    static int user() {\n        return 0;\n    }\n}\n",
            ),
        ],
        function: "d.Gate::gate",
        old: "int by)",
        new: "int by, int more)",
        now: "static int gate(int by, int more)",
        caller: "d.User::user",
        call: "Gate.gate(0)",
    },
    Pair {
        files: [
            (
                "d/Gate.kt",
                "package d\nobject Gate {\n    fun gate(by: Int): Int {\n        return by\n    }\n}\n",
            ),
            (
                "d/User.kt",
                "package d\nobject User {\n    fun user(): Int {\n        return 0\n    }\n}\n",
            ),
        ],
        function: "d.Gate::gate",
        old: "by: Int)",
        new: "by: Int, more: Int)",
        now: "fun gate(by: Int, more: Int): Int",
        caller: "d.User::user",
        call: "Gate.gate(0)",
    },
    Pair {
        files: [
            (
                "g/gate.go",
                "package g\n\nfunc Gate(by int) int {\n\treturn by\n}\n",
            ),
            (
                "g/user.go",
                "package g\n\nfunc User() int {\n\treturn 0\n}\n",
            ),
        ],
        function: "g/gate.go::Gate",
        old: "by int)",
        new: "by int, more int)",
        now: "func Gate(by int, more int) int",
        caller: "g/user.go::User",
        call: "Gate(0)",
    },
];

/// The one who writes the call has not seen that the function is another one now.
#[test]
fn a_call_to_what_somebody_changed_says_so() {
    for pair in PAIRS {
        let ws = Workspace::with(&pair.files);
        let (first, second) = (ws.agent("first"), ws.agent("second"));
        let answer = first.replace(pair.function, pair.old, pair.new);
        assert_quiet(&answer);

        let answer = second.replace(pair.caller, "0", pair.call);
        let function = pair.function.to_string();
        let caller = vec![pair.caller.to_string()];
        assert_eq!(
            said(&answer, OTHERS),
            [(function, json!(pair.now), caller)],
            "{answer}"
        );
        // Once is enough.
        assert_quiet(&second.ask());
        assert_quiet(&second.replace(pair.caller, pair.call, &format!("{} + 1", pair.call)));
    }
}

/// The call was there first. Both hear of it: the one who changes the function at once, and
/// the one who wrote the call when it next asks something.
#[test]
fn a_change_to_what_is_called_is_told_to_both() {
    for pair in PAIRS {
        let ws = Workspace::with(&pair.files);
        let (first, second) = (ws.agent("first"), ws.agent("second"));
        assert_quiet(&second.replace(pair.caller, "0", pair.call));

        let answer = first.replace(pair.function, pair.old, pair.new);
        let function = pair.function.to_string();
        let caller = vec![pair.caller.to_string()];
        let expected = [(function, json!(pair.now), caller)];
        assert_eq!(said(&answer, USED), expected, "{answer}");
        assert!(answer.get(OTHERS).is_none(), "{answer}");

        assert_eq!(said(&second.ask(), OTHERS), expected);
        assert_quiet(&second.ask());
        assert_quiet(&first.ask());
    }
}

#[test]
fn what_is_deleted_is_told_the_same_way() {
    for pair in PAIRS {
        let gone = |used_in: &str| {
            [(
                pair.function.to_string(),
                Value::Null,
                vec![used_in.to_string()],
            )]
        };

        let ws = Workspace::with(&pair.files);
        let (first, second) = (ws.agent("first"), ws.agent("second"));
        second.replace(pair.caller, "0", pair.call);
        let answer = first.delete(pair.function);
        assert_eq!(said(&answer, USED), gone(pair.caller), "{answer}");
        assert_eq!(said(&second.ask(), OTHERS), gone(pair.caller));

        let ws = Workspace::with(&pair.files);
        let (first, second) = (ws.agent("first"), ws.agent("second"));
        assert_quiet(&first.delete(pair.function));
        let answer = second.replace(pair.caller, "0", pair.call);
        assert_eq!(said(&answer, OTHERS), gone(pair.caller), "{answer}");
    }
}

/// Most agents change files with an editor. What matters is that it changed.
#[test]
fn a_change_that_an_editor_made_counts_as_well() {
    for pair in PAIRS {
        let ws = Workspace::with(&pair.files);
        let agent = ws.agent("agent");
        agent.replace(pair.caller, "0", pair.call);
        ws.edit(pair.files[0].0, pair.old, pair.new);
        let answer = agent.ask();
        let caller = vec![pair.caller.to_string()];
        assert_eq!(
            said(&answer, OTHERS),
            [(pair.function.to_string(), json!(pair.now), caller)],
            "{answer}"
        );
    }
}

/// Nobody has to look again for what stays as it was for its callers.
#[test]
fn a_change_inside_of_a_function_is_nobody_elses_business() {
    for pair in PAIRS {
        let ws = Workspace::with(&pair.files);
        let (first, second) = (ws.agent("first"), ws.agent("second"));
        second.replace(pair.caller, "0", pair.call);
        let body = ws.read(pair.files[0].0);
        let body = body
            .lines()
            .find(|l| l.trim().starts_with("return") || l.trim() == "by");
        let line = body.unwrap().to_string();
        let inside = line.replace("by", "by + by");
        assert_quiet(&first.replace(pair.function, &line, &inside));
        assert_quiet(&second.ask());
        // Nor is how it is laid out.
        let name = pair.function.rsplit("::").next().unwrap();
        let (one, two) = (format!("{name}("), format!("{name}(\n        "));
        ws.edit(pair.files[0].0, &one, &two);
        assert_quiet(&second.ask());
    }
}

/// An agent on its own knows what it did. It changes a function and then what calls it.
#[test]
fn what_an_agent_did_itself_is_not_news_to_it() {
    for pair in PAIRS {
        let ws = Workspace::with(&pair.files);
        let agent = ws.agent("agent");
        agent.replace(pair.caller, "0", pair.call);
        let answer = agent.replace(pair.function, pair.old, pair.new);
        assert_eq!(said(&answer, USED).len(), 1, "{answer}");
        assert_quiet(&agent.replace(pair.caller, pair.call, &format!("1 + {}", pair.call)));
        assert_quiet(&agent.ask());
        agent.delete(pair.function);
        assert_quiet(&agent.ask());
        // One that changes something it never called hears nothing either.
        let name = pair.caller.rsplit("::").next().unwrap();
        ws.edit(pair.files[1].0, &format!("{name}("), "other(");
        assert!(agent.ask().get(USED).is_none());
    }
}

/// Agents of one client can share its server. Then only their names tell them apart.
#[test]
fn agents_that_share_a_server_are_told_apart_by_name() {
    let pair = &PAIRS[0];
    let ws = Workspace::with(&pair.files);
    let mut agent = ws.agent("first");
    agent.replace(pair.function, pair.old, pair.new);
    agent.name = "second";
    let answer = agent.replace(pair.caller, "0", pair.call);
    assert_eq!(said(&answer, OTHERS).len(), 1, "{answer}");
    // The first hears that it broke a call, and nobody hears what is for somebody else.
    agent.name = "first";
    let answer = agent.replace(pair.function, "more: u32", "more: u64");
    assert_eq!(said(&answer, USED).len(), 1, "{answer}");
    assert_quiet(&agent.ask());
    agent.name = "third";
    assert_quiet(&agent.add(pair.caller, "fn third() {}"));
    agent.name = "second";
    let answer = agent.add(pair.caller, "fn also() {}");
    assert_eq!(said(&answer, OTHERS).len(), 1, "{answer}");
}

/// The callers of what is somewhere else now have to say so in most languages.
#[test]
fn what_is_moved_is_told_with_where_it_is() {
    let pair = &PAIRS[0];
    let ws = Workspace::with(&pair.files);
    let (first, second) = (ws.agent("first"), ws.agent("second"));
    second.replace(pair.caller, "0", pair.call);
    std::fs::write(ws.0.join("src/new.rs"), pair.files[0].1).unwrap();
    std::fs::remove_file(ws.0.join(pair.files[0].0)).unwrap();
    assert_quiet(&first.ask());
    let answer = second.ask();
    assert_eq!(said(&answer, OTHERS).len(), 1, "{answer}");
    let moved = &answer[OTHERS]["declarations"][0];
    assert_eq!(moved["moved_to"], "src/new.rs::gate", "{answer}");
}

/// A name can be that of several things, and an agent should hear only about the one it uses.
#[test]
fn something_else_of_the_same_name_is_not_meant() {
    let ws = Workspace::with(&[
        (
            "src/a.rs",
            "pub struct Gate;\nimpl Gate {\n    pub fn open(&self) -> u32 {\n        1\n    }\n}\n",
        ),
        (
            "src/b.rs",
            "pub struct Door;\nimpl Door {\n    pub fn open(&self) -> u32 {\n        1\n    }\n}\n",
        ),
        (
            "src/c.rs",
            "use crate::b::Door;\npub fn user(door: &Door) -> u32 {\n    0\n}\n",
        ),
    ]);
    let (first, second) = (ws.agent("first"), ws.agent("second"));
    second.replace("user", "0", "door.open()");
    assert_quiet(&first.replace("src/a.rs::Gate::open", "&self", "&self, by: u32"));
    assert_quiet(&second.ask());
    let answer = first.replace("src/b.rs::Door::open", "&self", "&self, by: u32");
    assert_eq!(said(&answer, USED).len(), 1, "{answer}");
    assert_eq!(said(&second.ask(), OTHERS).len(), 1);
}

/// Whoever builds one of these names every field of it.
#[test]
fn another_field_is_a_change_for_whoever_uses_the_type() {
    let ws = Workspace::with(&[
        ("src/a.rs", "pub struct Gate {\n    pub depth: u32,\n}\n"),
        (
            "src/b.rs",
            "use crate::a::Gate;\npub fn user() -> u32 {\n    0\n}\n",
        ),
    ]);
    let (first, second) = (ws.agent("first"), ws.agent("second"));
    second.replace("user", "0", "Gate { depth: 1 }.depth");
    let answer = first.replace(
        "Gate",
        "pub depth: u32,",
        "pub depth: u32,\n    pub width: u32,",
    );
    assert_eq!(said(&answer, USED).len(), 1, "{answer}");
    let answer = second.ask();
    assert_eq!(said(&answer, OTHERS).len(), 1, "{answer}");
    // It stays at that when both of them go on.
    for depth in ["2", "3"] {
        let text = second.text("user");
        let (_, was) = text.split_once("depth: ").unwrap();
        let (was, _) = was.split_once(' ').unwrap();
        assert_quiet(&second.replace("user", &format!(": {was} "), &format!(": {depth} ")));
        let other = format!("pub struct Other{depth} {{\n    pub depth: u32,\n}}");
        assert_quiet(&first.add("Gate", &other));
    }
}

/// Somebody saves a file as they had it, and what was written to it in between is gone.
#[test]
fn a_change_that_somebody_undid_is_told() {
    let ws = Workspace::with(&[("src/lib.rs", SUM)]);
    let agent = ws.agent("agent");
    let stale = ws.read("src/lib.rs");
    agent.replace("sum", "_more = 1", "_more = 2");
    assert_quiet(&agent.add("sum", "pub fn also() -> u32 {\n    2\n}"));
    assert_quiet(&agent.ask());
    std::fs::write(ws.0.join("src/lib.rs"), stale).unwrap();
    let answer = agent.ask();
    assert_eq!(
        answer[OTHERS]["undone"],
        json!(["src/lib.rs::also", "src/lib.rs::sum"]),
        "{answer}"
    );
    assert_quiet(&agent.ask());
}
