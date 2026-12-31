//! A server that is started in a repository without an index reads it itself.
//!
//! It answered from nothing. `axiom_search_regex` said `matches_count: 0` for text that is
//! in the repository, which an agent takes for "there is no such thing", and the other tools
//! asked for an `axiom scan` that no tool does and that is on nobody's `PATH`. Of the 34
//! repositories on the machine where this was found two had an index, and no agent had used
//! axiom in any of the others.

use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "axiom-nobody-scanned-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        Self(dir)
    }

    /// With two files that are read, as `git init` and an editor leave it.
    fn repository() -> Self {
        let dir = Self::new();
        std::fs::create_dir(dir.0.join(".git")).unwrap();
        dir.write("src/gate.py", "def is_open(depth):\n    return depth > 0\n");
        dir.write(
            "src/test_gate.py",
            "from gate import is_open\n\ndef test_open():\n    assert is_open(1)\n",
        );
        dir
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn index(&self) -> PathBuf {
        self.0.join(".axiom/index.json")
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a server in `dir` answers to these calls: whether it is an error, and the answer.
fn ask(dir: &Path, env: &[(&str, &Path)], calls: &[(&str, Value)]) -> Vec<(bool, Value)> {
    let mut serve = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .arg("serve")
        .current_dir(dir)
        .env_remove("AXIOM_AUTO_REFRESH")
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn axiom serve");
    let mut stdin = serve.stdin.take().unwrap();
    for (id, (name, arguments)) in calls.iter().enumerate() {
        let params = json!({"name": name, "arguments": arguments});
        let call = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params});
        writeln!(stdin, "{call}").unwrap();
    }
    drop(stdin);
    let out = serve.wait_with_output().expect("wait for serve");
    let out = String::from_utf8(out.stdout).unwrap();
    let answers = out.lines().map(|line| {
        let line: Value = serde_json::from_str(line).unwrap();
        let text = line["result"]["content"][0]["text"].as_str();
        let text = text.unwrap_or_else(|| panic!("no answer in {line}"));
        let is_error = line["result"]["isError"] == true;
        (is_error, serde_json::from_str(text).unwrap())
    });
    answers.collect()
}

fn search(text: &str) -> (&'static str, Value) {
    ("axiom_search_regex", json!({"query": text}))
}

fn query(symbol: &str) -> (&'static str, Value) {
    ("axiom_query_symbol", json!({"symbol_path": symbol}))
}

/// Refused, and with the reason: nobody may take it for "there is no such text".
fn assert_refused(answer: &(bool, Value), because: &str) {
    let (is_error, answer) = answer;
    assert!(is_error, "an answer from nothing: {answer}");
    let why = answer["error"].as_str().unwrap_or_default();
    assert!(why.contains(because), "{because:?} is not in {answer}");
    assert!(answer.get("matches_count").is_none(), "{answer}");
}

#[test]
fn it_is_read_when_the_first_question_comes() {
    let repo = Dir::repository();
    let radius = json!({"symbol_path": "is_open"});
    // From a directory below the top, which is where the keys start all the same.
    let answers = ask(
        &repo.0.join("src/deep"),
        &[],
        &[
            search("return depth > 0"),
            query("is_open"),
            ("axiom_get_blast_radius", radius),
        ],
    );
    assert_eq!(answers[0].1["matches_count"], 1, "{}", answers[0].1);
    assert_eq!(answers[1].1["symbol_path"], "src/gate.py::is_open");
    assert_eq!(
        answers[2].1["impacted_tests"],
        json!(["src/test_gate.py::test_open"])
    );
    for (_, answer) in &answers {
        assert!(answer.get("index_stale").is_none(), "{answer}");
    }
    // A question is no reason to add a file to somebody's repository.
    assert!(!repo.0.join(".axiom").exists());
    assert!(!repo.0.join("src/deep/.axiom").exists());
}

/// The first change is what makes the index file, and it has to have the rest of the code in
/// it. With the one symbol alone, the next server knew that symbol and nothing else.
#[test]
fn a_recorded_change_leaves_an_index_of_all_of_it() {
    let repo = Dir::repository();
    let change = json!({
        "node_id": "n1",
        "symbol_path": "is_open",
        "content": "def is_open(depth):\n    return depth > 1",
    });
    // One that is only tried out is nobody else's business, and stays out of the file.
    let tried = json!({
        "node_id": "n2",
        "symbol_path": "test_open",
        "content": "def test_open():\n    tried_out()",
        "speculative": true,
    });
    let calls = [
        ("axiom_apply_mutation", tried),
        ("axiom_apply_mutation", change),
    ];
    let answers = ask(&repo.0, &[], &calls);
    assert_eq!(answers[1].1["status"], "APPLIED", "{}", answers[1].1);
    let saved = std::fs::read_to_string(repo.index()).unwrap();
    assert!(saved.contains("src/test_gate.py::test_open"), "{saved}");
    assert!(!saved.contains("tried_out"), "{saved}");

    let answers = ask(&repo.0, &[], &[query("test_open"), query("is_open")]);
    let (_, test) = &answers[0];
    assert_eq!(test["symbol_path"], "src/test_gate.py::test_open", "{test}");
    assert!(test.get("index_stale").is_none(), "{test}");
    assert_eq!(answers[1].1["symbol_path"], "src/gate.py::is_open");
}

/// There is no telling how much is below a directory that is no repository: a client can
/// start its servers in the home directory or at the root of a disk.
#[test]
fn what_is_no_repository_is_not_read_and_not_answered_for() {
    let dir = Dir::new();
    dir.write("src/gate.py", "def is_open(depth):\n    return depth > 0\n");
    let answers = ask(&dir.0, &[], &[search("return depth"), query("is_open")]);
    assert_refused(&answers[0], "axiom scan");
    assert_refused(&answers[1], "axiom scan");
}

/// Some keep the home directory itself in git, for the settings in it.
#[test]
fn the_home_directory_is_not_read_though_it_is_a_repository() {
    let home = Dir::repository();
    let refused = |home_is: &Path, started_in: &Path| {
        let env = [("HOME", home_is), ("USERPROFILE", home_is)];
        let answers = ask(started_in, &env, &[search("return depth")]);
        assert_refused(&answers[0], "axiom scan");
    };
    refused(&home.0, &home.0.join("src"));
    // Nor is one around it.
    refused(&home.0.join("src"), &home.0.join("src/deep"));
    // The settings can have another name for it than the system does.
    #[cfg(unix)]
    let (_other, same) = {
        let other = Dir::new();
        let link = other.0.join("home");
        std::os::unix::fs::symlink(&home.0, &link).unwrap();
        (other, link)
    };
    #[cfg(windows)]
    let same = PathBuf::from(home.0.to_string_lossy().to_uppercase());
    refused(&same, &home.0.join("src"));
    // Where it is cannot be found out, so this can be it.
    refused(&home.0.join("nowhere"), &home.0.join("src"));
}

/// Reading the tree for a question can be turned off, and that goes for the first one too.
#[test]
fn it_is_not_read_when_reading_is_turned_off() {
    let repo = Dir::repository();
    let env = [("AXIOM_AUTO_REFRESH", Path::new("off"))];
    let answers = ask(&repo.0, &env, &[search("return depth"), query("is_open")]);
    assert_refused(&answers[0], "AXIOM_AUTO_REFRESH");
    assert_refused(&answers[1], "AXIOM_AUTO_REFRESH");
}

/// All of it can be in a language that has no parser here. Its text is searched, and that a
/// symbol is not found has a reason beside it.
#[test]
fn a_repository_in_no_language_that_has_a_parser_is_searched_and_has_no_symbols() {
    let repo = Dir::new();
    std::fs::create_dir(repo.0.join(".git")).unwrap();
    // There is nothing to search yet, and an answer of nothing would be about nothing.
    let answers = ask(&repo.0, &[], &[search("class_name EnemyBase")]);
    assert_refused(&answers[0], "no file");

    repo.write("src/enemy.gd", "class_name EnemyBase\n");
    let calls = [search("class_name EnemyBase"), query("EnemyBase")];
    let answers = ask(&repo.0, &[], &calls);
    let (is_error, found) = &answers[0];
    assert!(!is_error, "{found}");
    assert_eq!(found["matches"][0]["file_path"], "src/enemy.gd", "{found}");
    assert_refused(&answers[1], "no file");
}

/// An index from an older axiom does not say which files it was made from. With the setting that
/// keeps the tree from being read in its place, all that is left is to say so.
#[test]
fn an_old_index_is_answered_from_with_a_warning_where_nothing_may_be_read() {
    let repo = Dir::repository();
    repo.write("pom.xml", "<a>NEEDLE</a>\n");
    let scan = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .args(["scan", "--path", "."])
        .current_dir(&repo.0)
        .output()
        .unwrap();
    assert!(scan.status.success(), "{scan:?}");
    let saved = std::fs::read_to_string(repo.index()).unwrap();
    let mut saved: Value = serde_json::from_str(&saved).unwrap();
    assert!(!saved["sources"].is_null(), "it says what it was made from");
    saved.as_object_mut().unwrap().remove("sources");
    std::fs::write(repo.index(), saved.to_string()).unwrap();
    repo.write("src/gate.py", "def is_shut(depth):\n    return depth < 1\n");

    let off = [("AXIOM_AUTO_REFRESH", Path::new("off"))];
    let answers = ask(&repo.0, &off, &[query("is_open"), search("NEEDLE")]);
    for (_, answer) in &answers {
        let why = answer["index_stale"]["reason"].as_str().unwrap_or_default();
        assert!(why.contains("AXIOM_AUTO_REFRESH is off"), "{answer}");
    }
    assert_eq!(answers[0].1["symbol_path"], "src/gate.py::is_open");
    // Nobody has looked which other files there are.
    let left_out = answers[1].1["not_searched"].as_str().unwrap_or_default();
    assert!(left_out.contains("pom.xml"), "{}", answers[1].1);

    let answers = ask(&repo.0, &[], &[query("is_shut"), search("NEEDLE")]);
    for (_, answer) in &answers {
        assert!(answer.get("index_stale").is_none(), "{answer}");
    }
    assert_eq!(answers[0].1["symbol_path"], "src/gate.py::is_shut");
    assert_eq!(answers[1].1["matches_count"], 1, "{}", answers[1].1);
}
