//! A server that is started in a git worktree reads and writes that worktree.
//!
//! Agents that work side by side are often given a worktree each, in a directory of the
//! repository such as `.claude/worktrees`. The server looked upwards for an index, found the
//! one of the main checkout, and answered from there. What the agent wrote with it went into
//! the files of the main checkout as well, where somebody else was working.

use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const GATE: &str = "def gate(by):\n    return by\n";

/// A repository with one commit, that was scanned.
struct Repo(PathBuf);

impl Repo {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("axiom-worktree-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        let repo = Self(dir);
        repo.write("src/gate.py", GATE);
        repo.write(".gitignore", "ignored/\n.axiom/\n");
        git(&repo.0, &["init", "-q"]);
        repo.commit(&repo.0);
        repo
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn commit(&self, dir: &Path) {
        git(dir, &["add", "-A"]);
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        git(dir, &[&who[..], &["commit", "-qm", "one"]].concat());
    }

    fn scan(&self) {
        let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .args(["scan", "--path", "."])
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// What a server in `dir` answers to one call.
fn ask(dir: &Path, tool: &str, arguments: Value) -> Value {
    let mut serve = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .arg("serve")
        .current_dir(dir)
        .env_remove("AXIOM_AUTO_REFRESH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let params = json!({ "name": tool, "arguments": arguments });
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
    writeln!(serve.stdin.take().unwrap(), "{call}").unwrap();
    let out = serve.wait_with_output().unwrap();
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// Where a server in `dir` looks: the files that have this text.
fn files_with(dir: &Path, text: &str) -> Vec<String> {
    let found = ask(dir, "axiom_search_regex", json!({ "query": text }));
    let matches = found["matches"]
        .as_array()
        .unwrap_or_else(|| panic!("{found}"));
    let file = |found: &Value| found["file_path"].as_str().unwrap().to_string();
    matches.iter().map(file).collect()
}

#[test]
fn a_worktree_inside_a_scanned_repository_is_read_and_written_itself() {
    let repo = Repo::new();
    // In a directory that a scan passes over, and in one that it does not.
    for (at, branch) in [(".agents/one", "one"), ("trees/two", "two")] {
        git(&repo.0, &["worktree", "add", "-q", "-b", branch, at]);
    }
    repo.scan();
    assert_eq!(files_with(&repo.0, "return by"), ["src/gate.py"]);

    for at in [".agents/one", "trees/two"] {
        let tree = repo.0.join(at);
        std::fs::write(
            tree.join("src/only_here.py"),
            "def only_here():\n    pass\n",
        )
        .unwrap();
        for dir in [tree.clone(), tree.join("src")] {
            assert_eq!(files_with(&dir, "only_here"), ["src/only_here.py"], "{at}");
        }
        let written = ask(
            &tree.join("src"),
            "axiom_apply_mutation",
            json!({
                "symbol_path": "gate",
                "write_source": true,
                "base_content": GATE,
                "content": GATE.replace("return by", "return by + 1"),
            }),
        );
        assert_eq!(written["status"], "WRITTEN", "{written}");
        let read = |dir: &Path| std::fs::read_to_string(dir.join("src/gate.py")).unwrap();
        assert!(read(&tree).contains("by + 1"), "{at}: {written}");
        assert!(!read(&repo.0).contains("by + 1"), "{at}: {written}");
        assert!(tree.join(".axiom/source_writes.jsonl").exists());
    }
    assert!(!repo.0.join(".axiom/source_writes.jsonl").exists());
}

/// What a scan from above goes into is a part of what is above, a repository or not.
#[test]
fn what_the_index_above_covers_is_answered_from_it() {
    let repo = Repo::new();
    repo.write("part/src/other.py", "def other():\n    pass\n");
    git(&repo.0.join("part"), &["init", "-q"]);
    repo.write("sub/src/third.py", "def third():\n    pass\n");
    repo.write("sub/.git", "gitdir: ../.git/modules/sub\n");
    repo.scan();
    for dir in ["src/deep", "part", "part/src", "sub/src"] {
        assert_eq!(
            files_with(&repo.0.join(dir), "return by"),
            ["src/gate.py"],
            "{dir}"
        );
    }
    // It does not go in here, so the index above says nothing about it.
    repo.write("ignored/clone/own.py", "def own():\n    pass\n");
    git(&repo.0.join("ignored/clone"), &["init", "-q"]);
    let clone = repo.0.join("ignored/clone");
    assert_eq!(files_with(&clone, "def own"), ["own.py"]);
    assert_eq!(files_with(&clone, "return by"), [""; 0]);
}
