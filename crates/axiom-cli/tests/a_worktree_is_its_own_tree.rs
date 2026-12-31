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
    /// The same files with nothing of git, as an archive has them.
    fn unpacked() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("axiom-worktree-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        let repo = Self(dir);
        repo.write("src/gate.py", GATE);
        repo.write(".gitignore", "ignored/\n.axiom/\n");
        repo
    }

    fn new() -> Self {
        let repo = Self::unpacked();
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
    ask_all(dir, &[(tool, arguments)]).remove(0)
}

/// What one server in `dir` answers to these calls of tools, one after the other.
fn ask_all(dir: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let call = |(tool, arguments): &(&str, Value)| {
        let params = json!({ "name": tool, "arguments": arguments });
        ("tools/call", params)
    };
    let requests: Vec<_> = calls.iter().map(call).collect();
    let answers = send(dir, &requests).into_iter().map(|answer| {
        let text = answer["result"]["content"][0]["text"].as_str();
        serde_json::from_str(text.unwrap_or_else(|| panic!("{answer}"))).unwrap()
    });
    answers.collect()
}

/// What one server in `dir` sends back for these requests.
fn send(dir: &Path, requests: &[(&str, Value)]) -> Vec<Value> {
    let mut serve = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .arg("serve")
        .current_dir(dir)
        .env_remove("AXIOM_AUTO_REFRESH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = serve.stdin.take().unwrap();
    for (id, (method, params)) in requests.iter().enumerate() {
        let call = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        writeln!(stdin, "{call}").unwrap();
    }
    drop(stdin);
    let out = serve.wait_with_output().unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    let answers = out.lines().map(serde_json::from_str);
    answers.collect::<Result<_, _>>().unwrap()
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

/// A change of `gate`, in the file.
fn change(to: &str) -> Value {
    json!({
        "symbol_path": "gate",
        "write_source": true,
        "base_content": GATE,
        "content": GATE.replace("return by", to),
    })
}

fn in_workspace(mut arguments: Value, workspace: &Path) -> Value {
    arguments["workspace"] = json!(workspace);
    arguments
}

/// Whether an answer says that it is about this directory.
fn is_about(answer: &Value, dir: &Path) -> bool {
    let said = answer["workspace"].as_str().unwrap_or_default();
    !said.is_empty() && Path::new(said).canonicalize().unwrap() == dir.canonicalize().unwrap()
}

/// A client gives its subagents the server that it has, and goes on in another directory
/// itself with the server it started before. In a worktree each of them asked a server that
/// knew the main checkout alone, and what it wrote went there (#193).
#[test]
fn a_call_says_which_checkout_it_is_about() {
    let repo = Repo::new();
    git(
        &repo.0,
        &["worktree", "add", "-q", "-b", "one", ".agents/one"],
    );
    let tree = repo.0.join(".agents/one");
    std::fs::write(
        tree.join("src/only_here.py"),
        "def only_here():\n    pass\n",
    )
    .unwrap();
    let read = |dir: &Path| std::fs::read_to_string(dir.join("src/gate.py")).unwrap();

    let mut calls = vec![
        ("axiom_query_symbol", json!({"symbol_path": "only_here"})),
        ("axiom_apply_mutation", change("return by + 1")),
        ("axiom_affected_tests", json!({})),
        (
            "axiom_run_tests",
            json!({"command": "git branch --show-current", "task_id": "t"}),
        ),
        (
            "axiom_attest_commit",
            json!({"prompt": "p", "symbol_path": "gate", "ctop_task_id": "t"}),
        ),
    ];
    for (_, arguments) in &mut calls {
        // Some directory of it is as good as the top.
        *arguments = in_workspace(arguments.take(), &tree.join("src"));
    }
    let answers = ask_all(&repo.0, &calls);
    for answer in &answers {
        assert!(is_about(answer, &tree), "{answer}");
    }
    assert_eq!(answers[0]["kind"], "function", "{}", answers[0]);
    assert_eq!(answers[1]["status"], "WRITTEN", "{}", answers[1]);
    assert!(read(&tree).contains("by + 1"));
    assert_eq!(read(&repo.0), GATE);
    let changed = answers[2]["changed_symbols"].to_string();
    assert!(changed.contains("gate"), "{}", answers[2]);
    let ran = answers[3]["stdout"].as_str().unwrap();
    assert_eq!(ran.trim(), "one", "{}", answers[3]);
    // The check is known where it ran, and so is the record.
    assert!(answers[4].get("error").is_none(), "{}", answers[4]);
    assert!(tree.join(".axiom/attestations.json").exists());
    assert!(!repo.0.join(".axiom").exists());
}

/// What changes files or gives a verdict is not done in a checkout that nobody named, when
/// there are several and the server is in the one that its client started in.
#[test]
fn what_could_be_the_wrong_checkout_is_asked_about() {
    let repo = Repo::new();
    git(
        &repo.0,
        &["worktree", "add", "-q", "-b", "one", ".agents/one"],
    );
    let tree = repo.0.join(".agents/one");
    let effects = [
        ("axiom_apply_mutation", change("return by + 1")),
        ("axiom_affected_tests", json!({})),
        (
            "axiom_run_tests",
            json!({"command": "git branch --show-current"}),
        ),
        // The ledger of the main checkout had a record for code that is not in it.
        (
            "axiom_record_verification",
            json!({"task_id": "t", "passed": true, "command": "pytest"}),
        ),
        (
            "axiom_attest_commit",
            json!({"prompt": "p", "symbol_path": "gate", "ctop_task_id": "t"}),
        ),
    ];
    for answer in ask_all(&repo.0, &effects) {
        let why = answer["error"]
            .as_str()
            .unwrap_or_else(|| panic!("{answer}"));
        assert!(why.contains("workspace"), "{why}");
        let named = answer["workspaces"].as_array().expect("named");
        assert_eq!(named.len(), 2, "{answer}");
        assert!(answer.get("stdout").is_none(), "{answer}");
    }
    let content = std::fs::read_to_string(repo.0.join("src/gate.py")).unwrap();
    assert_eq!(content, GATE);
    assert!(!repo.0.join(".axiom").exists());

    // A question is answered, and says from where.
    let gate = json!({"symbol_path": "gate"});
    let answer = ask(&repo.0, "axiom_query_symbol", gate.clone());
    assert!(is_about(&answer, &repo.0), "{answer}");
    // The one it is in can be named like any other.
    let written = ask(
        &repo.0,
        effects[0].0,
        in_workspace(effects[0].1.clone(), &repo.0),
    );
    assert_eq!(written["status"], "WRITTEN", "{written}");
    // A server that was started in a worktree is there for that one.
    let written = ask(&tree, effects[0].0, effects[0].1.clone());
    assert_eq!(written["status"], "WRITTEN", "{written}");

    // With the worktree gone there is nothing to ask.
    git(&repo.0, &["worktree", "remove", "--force", ".agents/one"]);
    let answer = ask(&repo.0, "axiom_query_symbol", gate);
    assert!(answer.get("workspace").is_none(), "{answer}");
    let affected = ask(&repo.0, "axiom_affected_tests", json!({}));
    assert!(affected.get("error").is_none(), "{affected}");
}

/// Neither said which checkout it was about, and a prompt could not be asked for another one.
#[test]
fn a_resource_and_a_prompt_say_which_checkout_they_are_about() {
    let repo = Repo::new();
    git(
        &repo.0,
        &["worktree", "add", "-q", "-b", "one", ".agents/one"],
    );
    let tree = repo.0.join(".agents/one");
    let only_here = "def only_here(by):\n    pass\n";
    std::fs::write(tree.join("src/only_here.py"), only_here).unwrap();
    let review = |arguments: Value| {
        let params = json!({"name": "axiom_review_patch", "arguments": arguments});
        ("prompts/get", params)
    };
    let of_one = json!({"symbol_path": "only_here"});
    let symbols = ("resources/read", json!({"uri": "axiom://symbols"}));
    let requests = [
        symbols.clone(),
        review(of_one.clone()),
        review(in_workspace(of_one.clone(), &tree.join("src"))),
        review(in_workspace(of_one.clone(), Path::new("src"))),
        ("prompts/list", json!({})),
    ];
    let answers = send(&repo.0, &requests);
    let resource = |answer: &Value| -> Value {
        let text = answer["result"]["contents"][0]["text"].as_str();
        serde_json::from_str(text.unwrap_or_else(|| panic!("{answer}"))).unwrap()
    };
    let prompt = |answer: &Value| {
        let text = answer["result"]["messages"][0]["content"]["text"].as_str();
        text.unwrap_or_else(|| panic!("{answer}")).to_string()
    };
    let said = |prompt: &str| {
        let named = prompt.split_once("\n\n### Checkout:\n");
        let (_, named) = named.unwrap_or_else(|| panic!("{prompt}"));
        json!({ "workspace": named.lines().next() })
    };
    assert!(is_about(&resource(&answers[0]), &repo.0), "{}", answers[0]);
    let (here, there) = (prompt(&answers[1]), prompt(&answers[2]));
    assert!(is_about(&said(&here), &repo.0), "{here}");
    assert!(!here.contains("def only_here"), "{here}");
    assert!(is_about(&said(&there), &tree), "{there}");
    assert!(there.contains("def only_here"), "{there}");
    let why = answers[3]["error"]["message"].as_str().unwrap_or_default();
    assert!(why.contains("absolute"), "{}", answers[3]);
    for declared in answers[4]["result"]["prompts"].as_array().unwrap() {
        let arguments = declared["arguments"].as_array().unwrap();
        let mut named = arguments.iter().filter(|a| a["name"] == "workspace");
        assert_eq!(named.next().expect("declared")["required"], false);
    }

    // With one checkout there is nothing to say.
    git(&repo.0, &["worktree", "remove", "--force", ".agents/one"]);
    let answers = send(&repo.0, &[symbols, review(json!({"symbol_path": "gate"}))]);
    let listed = resource(&answers[0]);
    assert!(listed.get("workspace").is_none(), "{listed}");
    let text = prompt(&answers[1]);
    assert!(!text.contains("Checkout"), "{text}");
}

/// Nothing outside of the repository is read because a call names it.
#[test]
fn a_directory_that_is_no_checkout_of_the_repository_is_refused() {
    let repo = Repo::new();
    let other = Repo::new();
    std::fs::write(other.0.join("src/secret.py"), "NEEDLE = 1\n").unwrap();
    for (named, why) in [
        (other.0.clone(), "checkout"),
        (repo.0.join("nowhere"), "checkout"),
        (PathBuf::from("src"), "absolute"),
    ] {
        let arguments = in_workspace(json!({"query": "NEEDLE"}), &named);
        let answer = ask(&repo.0, "axiom_search_regex", arguments);
        let error = answer["error"]
            .as_str()
            .unwrap_or_else(|| panic!("{answer}"));
        assert!(error.contains(why), "{named:?}: {error}");
    }
}

/// A scan goes into a submodule and into a repository that is not ignored, so what the server
/// knows is about them as well. A directory of git that names some other place is no checkout.
#[test]
fn what_the_server_has_read_is_no_other_checkout() {
    let repo = Repo::new();
    repo.write("part/src/other.py", "def other():\n    pass\n");
    git(&repo.0.join("part"), &["init", "-q"]);
    let search = json!({"query": "return by"});
    let part = repo.0.join("part/src");
    let answer = ask(
        &repo.0,
        "axiom_search_regex",
        in_workspace(search.clone(), &part),
    );
    assert_eq!(answer["matches_count"], 1, "{answer}");

    let other = Repo::new();
    git(
        &other.0,
        &["worktree", "add", "-q", "-b", "one", ".agents/one"],
    );
    let theirs = other.0.join(".agents/one");
    let link = theirs.join(".git").to_string_lossy().into_owned();
    repo.write(".git/worktrees/one/gitdir", &link);
    let answer = ask(&repo.0, "axiom_search_regex", in_workspace(search, &theirs));
    let error = answer["error"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));
    assert!(error.contains("checkout"), "{error}");
}

/// Make `at` a link to the directory `to`. On Windows a junction, which unlike a symbolic
/// link takes no privilege to make.
fn link(to: &Path, at: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).expect("link");
    #[cfg(windows)]
    {
        // To mklink a slash starts an option.
        let plain = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let made = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([plain(at), plain(to)])
            .output()
            .expect("run mklink");
        assert!(made.status.success(), "{made:?}");
    }
}

/// An archive can have a `.git` in it that names any repository of the machine it is unpacked
/// on. What is in the checkouts of that one was handed out as if they were those of this.
#[test]
fn a_directory_that_names_a_repository_is_no_checkout_of_it() {
    let other = Repo::new();
    git(
        &other.0,
        &["worktree", "add", "-q", "-b", "one", ".agents/one"],
    );
    let worktree = other.0.join(".agents/one");
    for dir in [&other.0, &worktree] {
        std::fs::write(dir.join("src/secret.py"), "NEEDLE = 1\n").unwrap();
    }
    let theirs = other.0.join(".git");
    let named = theirs.to_string_lossy().replace('\\', "/");
    let leads_to = |to: &str| (".git", format!("gitdir: {to}\n"));
    let ways: [(&[_], &[_]); 7] = [
        (&[leads_to(&named)], &[]),
        (&[leads_to(&format!("{named}/worktrees/one"))], &[]),
        (&[(".git/commondir", named.clone())], &[]),
        (
            &[
                leads_to("kept"),
                ("kept/gitdir", "../.git\n".to_string()),
                ("kept/commondir", named.clone()),
            ],
            &[],
        ),
        (&[], &[(".git", theirs.clone())]),
        (&[], &[(".git/worktrees", theirs.join("worktrees"))]),
        // On Windows this is on another machine, and is not looked for.
        (&[leads_to("//host.invalid/share/.git")], &[]),
    ];
    for (files, links) in ways {
        let unpacked = Repo::unpacked();
        for (name, text) in files {
            unpacked.write(name, text);
        }
        for (at, to) in links {
            link(to, &unpacked.0.join(at));
        }
        for dir in [&other.0, &worktree] {
            let search = in_workspace(json!({"query": "NEEDLE"}), dir);
            let answer = ask(&unpacked.0, "axiom_search_regex", search);
            let error = answer["error"]
                .as_str()
                .unwrap_or_else(|| panic!("{files:?} {links:?}: {answer}"));
            assert!(error.contains("checkout"), "{error}");
            // Nor is it told where they are.
            let told = answer.get("workspaces");
            assert!(told.is_none(), "{files:?} {links:?}: {answer}");
        }
        // It is one directory, so nothing has to be asked about it.
        let affected = ask(&unpacked.0, "axiom_search_regex", json!({"query": "gate"}));
        assert_eq!(affected["matches_count"], 1, "{affected}");
    }
}

/// The directory of git that belongs to a submodule is in that of the repository around it.
#[test]
fn a_submodule_has_worktrees_of_its_own() {
    let (part, whole) = (Repo::new(), Repo::new());
    let from = part.0.to_string_lossy().replace('\\', "/");
    let add = ["-c", "protocol.file.allow=always", "submodule", "--quiet"];
    git(&whole.0, &[&add[..], &["add", &from, "part"]].concat());
    let module = whole.0.join("part");
    git(&module, &["config", "core.autocrlf", "false"]);
    std::fs::write(module.join("src/gate.py"), GATE).unwrap();
    git(
        &module,
        &["worktree", "add", "-q", "-b", "one", "../ignored/one"],
    );
    let worktree = whole.0.join("ignored/one");
    for (here, there) in [(&module, &worktree), (&worktree, &module)] {
        let written = ask(
            here,
            "axiom_apply_mutation",
            in_workspace(change("return by + 1"), there),
        );
        assert_eq!(written["status"], "WRITTEN", "{here:?}: {written}");
        assert!(is_about(&written, there), "{written}");
        let read = |dir: &Path| std::fs::read_to_string(dir.join("src/gate.py")).unwrap();
        assert!(read(there).contains("by + 1"), "{here:?}");
        assert_eq!(read(here), GATE, "{here:?}");
        std::fs::write(there.join("src/gate.py"), GATE).unwrap();
    }
    // The repository around it is another one.
    let search = in_workspace(json!({"query": "gate"}), &whole.0);
    let answer = ask(&module, "axiom_search_regex", search);
    let error = answer["error"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));
    assert!(error.contains("checkout"), "{error}");
}

/// Windows logs in to a machine that a path names as soon as somebody looks at the path, and a
/// call can have any path in it.
#[test]
fn a_path_to_another_machine_is_not_looked_at() {
    let repo = Repo::new();
    for named in [
        r"\\host.invalid\share",
        "//host.invalid/share/src",
        r"\\?\UNC\host.invalid\share",
        r"\\?\GLOBALROOT\Device\Mup\host.invalid\share",
        r"\\.\pipe\gate",
    ] {
        let search = json!({"query": "gate", "workspace": named});
        let answer = ask(&repo.0, "axiom_search_regex", search);
        let error = answer["error"]
            .as_str()
            .unwrap_or_else(|| panic!("{named}: {answer}"));
        // Anywhere else these are the names of directories, and there are none of those.
        if cfg!(windows) {
            assert!(error.contains("not on a drive"), "{named}: {error}");
        }
    }
}
