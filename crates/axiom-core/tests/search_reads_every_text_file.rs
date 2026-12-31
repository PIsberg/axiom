//! A search reads all the text there is, and says what it left out.
//!
//! It read the files that have a parser. `maven-surefire-plugin` in a repository of Maven had
//! `matches_count: 0`, and so had `class_name EnemyBase` in one with 1,076 files of GDScript:
//! an agent takes that for "there is no such text", and nothing in the answer said that the
//! file it is in had not been read (#148).

use axiom_core::AxiomMcpServer;
use axiom_core::mcp::JsonRpcRequest;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Workspace(PathBuf, AxiomMcpServer);

impl Workspace {
    fn new(files: &[(&str, &[u8])]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "axiom-searches-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (name, text) in files {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let path = dir.join(".axiom/index.json");
        let index = axiom_ast::AstIndex::new();
        index.scan_directory(&dir).expect("scan");
        index.save_to_disk(&path).expect("save");
        let server = AxiomMcpServer::with_index(Some(&path)).expect("server");
        Self(dir, server)
    }

    async fn search(&self, arguments: Value) -> Value {
        let params = json!({"name": "axiom_search_regex", "arguments": arguments});
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/call".into(),
            params: Some(params),
        };
        let result = self.1.handle_request(request).await.result.expect("result");
        let text = result["content"][0]["text"].as_str().expect("text");
        serde_json::from_str(text).expect("json")
    }

    /// Where a text was found, as `file:line`.
    async fn places(&self, text: &str) -> Vec<String> {
        let answer = self.search(json!({"query": text})).await;
        let matches = answer["matches"].as_array().expect("matches");
        let place = |hit: &Value| {
            let file = hit["file_path"].as_str().unwrap();
            format!("{file}:{}", hit["line_number"])
        };
        matches.iter().map(place).collect()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn a_text_is_found_in_a_file_that_has_no_parser() {
    let ws = Workspace::new(&[
        ("src/gate.py", b"NEEDLE = 1\n"),
        // Code is code, whatever it has in it.
        (
            "src/key.py",
            b"KEY = '''\n-----BEGIN PRIVATE KEY-----\n'''\nNEEDLE = 1\n",
        ),
        ("pom.xml", b"<project>\n  <a>NEEDLE</a>\n</project>\n"),
        ("game/enemy.gd", b"class_name NEEDLE\n"),
        ("Dockerfile", b"FROM scratch\nENV NEEDLE=1\n"),
        (".github/workflows/ci.yml", b"name: NEEDLE\n"),
        // What shows how a file with secrets is written, or writes about one, has none.
        (".cargo/config.toml", b"[alias]\nNEEDLE = \"test\"\n"),
        (".env.example", b"KEY=NEEDLE\n"),
        ("a.tfvars.example", b"key = \"NEEDLE\"\n"),
        ("secrets.example.yaml", b"key: NEEDLE\n"),
        (
            "keys.md",
            b"NEEDLE: it starts with `-----BEGIN PRIVATE KEY-----`.\n",
        ),
        // Nor has one that goes on with something long that is no key.
        (
            "guide.md",
            b"NEEDLE `-----BEGIN PRIVATE KEY-----` is in src/main/java/com/example/security/KeyReaderTest\nat 8d969eef6ecad3c29a3a629280e686cf0c3f5d5a86aff3ca12020c923adc6c92\n",
        ),
        // One that has a parser and is in a directory that is not indexed.
        (".github/scripts/check.py", b"NEEDLE = 2\n"),
        // One that no parser reads, for two letters in Latin-1 (#188).
        // That it has a key in it is no reason to say that there is no NEEDLE.
        (
            "src/Old.java",
            b"class Old {} // gr\xfc\xdfe NEEDLE\n/*\n-----BEGIN PRIVATE KEY-----\n*/\n",
        ),
        // PowerShell writes this.
        ("notes.txt", b"\xff\xfeN\0E\0E\0D\0L\0E\0"),
    ]);
    // What is indexed comes first, and then the others by their names.
    let expected = [
        "src/gate.py:1",
        "src/key.py:4",
        ".cargo/config.toml:2",
        ".env.example:1",
        ".github/scripts/check.py:1",
        ".github/workflows/ci.yml:1",
        "Dockerfile:2",
        "a.tfvars.example:1",
        "game/enemy.gd:1",
        "guide.md:1",
        "keys.md:1",
        "notes.txt:1",
        "pom.xml:2",
        "secrets.example.yaml:1",
        "src/Old.java:1",
    ];
    assert_eq!(ws.places("NEEDLE").await, expected);
    let pattern = json!({"query": "class_name N[A-Z]+", "mode": "regex"});
    assert_eq!(ws.search(pattern).await["matches_count"], 1);

    // As they are now, and not as they were when the server started.
    std::fs::write(ws.0.join("pom.xml"), "<project/>\n").unwrap();
    std::fs::write(ws.0.join("new.md"), "a NEEDLE\n").unwrap();
    std::fs::remove_file(ws.0.join("Dockerfile")).unwrap();
    // Its symbols are kept when it can no longer be read, and its old text is not what it says.
    std::fs::write(ws.0.join("src/gate.py"), b"# \xfc\nNEEDLE = 1\n").unwrap();
    let places = ws.places("NEEDLE").await;
    for (place, is_there) in [
        ("new.md:1", true),
        ("src/gate.py:2", true),
        ("src/gate.py:1", false),
    ] {
        let is_named = places.contains(&place.to_string());
        assert_eq!(is_named, is_there, "{place}: {places:?}");
    }
    assert_eq!(places.len(), expected.len() - 1, "{places:?}");
}

/// What is left out is left out on purpose, and nobody may take it for searched.
#[tokio::test]
async fn an_answer_of_nothing_says_what_was_not_looked_at() {
    let large = [b"NEEDLE\n".as_slice(), &vec![b'a'; 9 << 20]].concat();
    let ws = Workspace::new(&[
        ("src/gate.py", b"def is_open(): pass\n"),
        ("README.md", b"A gate.\n"),
        (".gitignore", b"out/\n"),
        ("out/log.txt", b"NEEDLE\n"),
        ("node_modules/a/index.md", b"NEEDLE\n"),
        (".idea/workspace.xml", b"NEEDLE\n"),
        ("logo.png", b"\x89PNG\0\0NEEDLE\n"),
        (".env", b"KEY=NEEDLE\n"),
        (".env.local", b"KEY=NEEDLE\n"),
        ("certs/server.pem", b"NEEDLE\n"),
        (".npmrc", b"//registry/:_authToken=NEEDLE\n"),
        (".cargo/credentials.toml", b"token = 'NEEDLE'\n"),
        ("infra/prod.tfvars", b"password = 'NEEDLE'\n"),
        ("infra/terraform.tfstate.backup", b"NEEDLE\n"),
        (
            "certs/bundle.crt",
            b"\xef\xbb\xbf-----BEGIN CERTIFICATE-----\n-----BEGIN PRIVATE KEY-----\nNEEDLE\n",
        ),
        ("infra/prod.tfvars.json", b"{\"password\": \"NEEDLE\"}\n"),
        (".env-prod", b"KEY=NEEDLE\n"),
        // A scan reads each .json, and a search does not say what is in this one.
        ("credentials.json", b"{\"key\": \"NEEDLE\"}\n"),
        ("infra/secrets.json", b"{\"key\": \"NEEDLE\"}\n"),
        ("infra/Secrets.toml", b"key = \"NEEDLE\"\n"),
        ("infra/secret.yaml", b"key: NEEDLE\n"),
        ("infra/credentials.yml", b"key: NEEDLE\n"),
        ("infra/secrets.prod.yaml", b"key: NEEDLE\n"),
        (
            ".cargo/config.toml",
            b"[registries.own]\ntoken = \"NEEDLE\"\n",
        ),
        (
            "setup.sh",
            b"cat > key <<END\n-----BEGIN RSA PRIVATE KEY-----\nNEEDLE\nEND\n",
        ),
        (
            ".cargo/config",
            b"[registries]\nown = { \"Token\" = \"NEEDLE\" }\n",
        ),
        // The key of a service account is one line of a file with any name, and a scan reads it.
        (
            "infra/robot.json",
            b"{\"key\": \"-----BEGIN PRIVATE KEY-----\\nMIIEvQIBADANBgkqhkiG9w0NEEDLE\"}\n",
        ),
        // The mark has something in front of it, and the key starts on the next line.
        (
            "infra/values.yaml",
            b"key: \"-----BEGIN PRIVATE KEY-----\n  MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj\n  NEEDLE\"\n",
        ),
        (
            "infra/values.toml",
            b"key = \"\"\"-----BEGIN EC PRIVATE KEY-----\nMHcCAQEEIIrYSSNQFaA2Hwf1duRSxKtLYX5CB04fSeQ6tF1aY/PuoAoGCCqGSM49\nNEEDLE\n\"\"\"\n",
        ),
        (
            "add-key.patch",
            b"+-----BEGIN PRIVATE KEY-----\r\n+MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj\r\n+NEEDLE\r\n",
        ),
        // It has headers before the key, all in one line.
        (
            "infra/locked.json",
            b"{\"key\": \"-----BEGIN RSA PRIVATE KEY-----\\nProc-Type: 4,ENCRYPTED\\nDEK-Info: AES-128-CBC,8D969EEF6ECAD3C29A3A629280E686CF\\n\\nq3k1TzVnYx0b8JmWcR5uHfLpE2sGoAi7DvKQyNt4XwZrB6eMhCjU9lSgPa+O/dIF\\nNEEDLE\"}\n",
        ),
        (
            "infra/signer.json",
            b"{\"key\": \"-----BEGIN PGP PRIVATE KEY BLOCK-----\\nVersion: GnuPG v2\\nComment: of the build\\n\\nlQOYBGNq3k1TzVnYx0b8JmWcR5uHfLpE2sGoAi7DvKQyNt4XwZrB6eMhCjU9lSgP\\nNEEDLE\"}\n",
        ),
        // One that no name gives away.
        (
            "deploy",
            b"-----BEGIN OPENSSH PRIVATE KEY-----\nNEEDLE\n-----END OPENSSH PRIVATE KEY-----\n",
        ),
        ("dump.sql", &large),
    ]);
    let answer = ws.search(json!({"query": "NEEDLE"})).await;
    assert_eq!(answer["matches"], json!([]), "{answer}");
    // gate.py, README.md and .gitignore.
    assert_eq!(answer["searched_files"], 3, "{answer}");
    let left_out = answer["not_searched"].as_str().expect("said");
    for named in [
        ".gitignore",
        "node_modules",
        "hidden",
        "binary",
        ".env",
        ".pem",
    ] {
        assert!(left_out.contains(named), "{named} is not in {left_out}");
    }
    assert_eq!(answer["too_large"], json!(["dump.sql"]), "{answer}");
}

/// Who renames something goes by the places that an answer has. With one match in it, nothing
/// said that `.claude/rules` and a file with a key had not been looked at.
#[tokio::test]
async fn an_answer_with_matches_names_what_was_left_out() {
    let key = b"-----BEGIN PRIVATE KEY-----\nNEEDLE\n";
    let ws = Workspace::new(&[
        ("src/gate.py", b"NEEDLE = 1\n"),
        (".claude/rules/gate.md", b"NEEDLE\n"),
        ("a/vendor/x.txt", b"NEEDLE\n"),
        ("b/vendor/x.txt", b"NEEDLE\n"),
        (".env", b"KEY=NEEDLE\n"),
        ("credentials.json", b"{\"key\": \"NEEDLE\"}\n"),
        ("setup.sh", key),
        // The tree says itself that these are no part of it.
        (".gitignore", b".venv/\nlocal.key\n"),
        (".venv/x.txt", b"NEEDLE\n"),
        ("local.key", b"NEEDLE\n"),
    ]);
    let answer = ws.search(json!({"query": "NEEDLE"})).await;
    assert_eq!(answer["matches_count"], 1, "{answer}");
    let directories = &answer["directories_not_searched"];
    assert_eq!(directories, &json!(["vendor", ".claude"]), "{answer}");
    let withheld = json!([".env", "credentials.json", "setup.sh"]);
    assert_eq!(answer["withheld_files"], withheld, "{answer}");

    // One of many is as good as all of them.
    for n in 0..30 {
        std::fs::write(ws.0.join(format!("{n:02}.pem")), key).unwrap();
    }
    let answer = ws.search(json!({"query": "NEEDLE"})).await;
    let withheld = answer["withheld_files"].as_array().expect("named");
    assert_eq!(withheld.len(), 21, "{answer}");
    assert_eq!(withheld[20], "and 13 more", "{answer}");

    let ws = Workspace::new(&[("a.py", b"NEEDLE = 1\n")]);
    let answer = ws.search(json!({"query": "NEEDLE"})).await;
    for nothing in ["directories_not_searched", "withheld_files"] {
        assert!(answer.get(nothing).is_none(), "{answer}");
    }
}

/// A search goes line by line, so a text of two lines was never found.
#[tokio::test]
async fn a_text_of_several_lines_is_refused() {
    let ws = Workspace::new(&[("a.py", b"x = 1\ny = 2\n")]);
    let answer = ws.search(json!({"query": "x = 1\ny = 2"})).await;
    let why = answer["error"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));
    assert!(why.contains("line"), "{why}");
    let nothing = ws.search(json!({"query": "1\\ny", "mode": "regex"})).await;
    let left_out = nothing["not_searched"].as_str().expect("said");
    assert!(left_out.contains("more than one line"), "{left_out}");
}

/// Twenty matches of twenty and twenty of five hundred looked the same.
#[tokio::test]
async fn a_limited_answer_says_that_there_is_more() {
    let ws = Workspace::new(&[("a.py", b"NEEDLE = 1\nNEEDLE = 2\n"), ("b.md", b"NEEDLE\n")]);
    for (limit, found, more) in [(1, 1, true), (2, 2, true), (3, 3, false), (4, 3, false)] {
        let answer = ws
            .search(json!({"query": "NEEDLE", "max_results": limit}))
            .await;
        assert_eq!(answer["matches_count"], found, "{limit}: {answer}");
        assert_eq!(answer["more_matches"] == true, more, "{limit}: {answer}");
    }
}

/// One line can be a whole file, as in JSON and JavaScript that a tool wrote.
#[tokio::test]
async fn a_long_line_is_shown_around_what_was_found() {
    let long = format!(
        "[{}\"NEEDLE\"{}]\n",
        "\"é\",".repeat(9000),
        ",1".repeat(9000)
    );
    let ws = Workspace::new(&[
        ("data.json", long.as_bytes()),
        ("data.csv", long.as_bytes()),
    ]);
    let answer = ws.search(json!({"query": "NEEDLE"})).await;
    assert_eq!(answer["matches_count"], 2, "{answer}");
    for hit in answer["matches"].as_array().unwrap() {
        let line = hit["line_content"].as_str().unwrap();
        assert!(line.contains("NEEDLE"), "{line}");
        assert!(line.chars().count() < 400, "{} characters", line.len());
        assert!(line.starts_with('…') && line.ends_with('…'), "{line}");
    }
}

/// Make `at` a link to the directory `to`. On Windows a junction, which unlike a symbolic
/// link takes no privilege to make.
fn link(to: PathBuf, at: PathBuf) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).expect("link");
    #[cfg(windows)]
    {
        // To mklink a slash starts an option.
        let plain = |path: PathBuf| path.to_string_lossy().replace('/', "\\");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([plain(at), plain(to)])
            .output()
            .expect("run mklink");
        assert!(made.status.success(), "{made:?}");
    }
}

/// A link in the tree gave a file another name, and by that one nothing said what it holds.
#[tokio::test]
async fn a_link_is_no_way_to_a_file_that_is_left_out() {
    let ws = Workspace::new(&[
        ("src/gate.py", b"x = 1\n"),
        (".env", b"KEY=NEEDLE\n"),
        (".secrets/token", b"NEEDLE\n"),
        // A scan reads these two kinds, and by the name of the link nothing said what they are.
        (".secrets/token.json", b"{\"token\": \"NEEDLE\"}\n"),
        (".cargo/config.toml", b"[registry]\ntoken = \"NEEDLE\"\n"),
        (
            "robot.json",
            b"{\"key\": \"-----BEGIN PRIVATE KEY-----\\nMIIEvQIBADANBgkqhkiG9w0NEEDLE\"}\n",
        ),
        ("tool", b"def tool():\n    return 'NEEDLE'\n"),
        (".gitignore", b"/local.txt\n"),
        ("local.txt", b"NEEDLE\n"),
        ("docs/a.md", b"NEEDLE\n"),
        ("docs/a.json", b"[\"NEEDLE\"]\n"),
        ("docs/a.py", b"NEEDLE = 1\n"),
    ]);
    link(ws.0.join(".secrets"), ws.0.join("open"));
    link(ws.0.join(".cargo"), ws.0.join("conf"));
    link(ws.0.join("docs"), ws.0.join("more"));
    // What has a parser for its name was read as code, so its lines were symbols as well.
    #[cfg(unix)]
    for (to, at) in [
        (".env", "notes.txt"),
        (".env", "settings.json"),
        (".env", "settings.py"),
        ("robot.json", "robot.py"),
        // Neither the name nor the text says what it is, only that the tree leaves it out.
        (".secrets/token", "token.py"),
        ("local.txt", "local.py"),
        ("tool", "tool.py"),
    ] {
        link(ws.0.join(to), ws.0.join(at));
    }
    // Code is there by both names.
    let mut expected = vec!["docs/a.json:1", "docs/a.py:1", "more/a.py:1"];
    if cfg!(unix) {
        expected.push("tool.py:2");
    }
    expected.extend(["docs/a.md:1", "tool:2"]);
    assert_eq!(ws.places("NEEDLE").await, expected);
    assert_eq!(ws.places("KEY").await, [""; 0]);

    let nothing = ws.search(json!({"query": "NOTHING"})).await;
    let left_out = nothing["not_searched"].as_str().expect("said");
    assert!(left_out.contains("links"), "{left_out}");
    // A name that makes code of a secret is left out, and said to be.
    let mut withheld = vec![".cargo/config.toml", ".env", "robot.json"];
    if cfg!(unix) {
        withheld.extend(["local.py", "robot.py", "settings.py", "token.py"]);
        withheld.sort();
    }
    assert_eq!(nothing["withheld_files"], json!(withheld), "{nothing}");
    assert_eq!(nothing["directories_not_searched"], json!([".secrets"]));
}
