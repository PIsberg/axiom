use axiom_proto::ProvenanceAttestation;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "axiom-githook-{}-{}-{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_export_slsa_command() {
    let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .arg("export-slsa")
        .output()
        .expect("run export-slsa");

    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("valid json output");
    assert!(parsed.is_array());
}

#[test]
fn test_git_hook_install_and_verify() {
    let dir = TempDir::new("hook_test");

    // Test install in tempdir
    let out_install = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .current_dir(dir.path())
        .args(["git-hook", "--install"])
        .output()
        .expect("run git-hook --install");

    assert!(out_install.status.success());
    let hook_file = dir.path().join(".git").join("hooks").join("pre-commit");
    assert!(hook_file.exists());
    let hook_content = std::fs::read_to_string(&hook_file).unwrap();
    assert!(hook_content.contains("axiom git-hook --verify"));

    // Test verify lenient mode (empty ledger succeeds with warning)
    let out_verify = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .current_dir(dir.path())
        .args(["git-hook", "--verify"])
        .output()
        .expect("run git-hook --verify");

    assert!(out_verify.status.success());
    let stdout = String::from_utf8_lossy(&out_verify.stdout);
    assert!(stdout.contains("Git / CI provenance verification passed"));
}

#[test]
fn test_git_hook_strict_fails_on_empty_ledger() {
    let dir = TempDir::new("strict_empty_test");

    let out_strict = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .current_dir(dir.path())
        .args(["git-hook", "--verify", "--strict"])
        .output()
        .expect("run git-hook --verify --strict");

    assert!(
        !out_strict.status.success(),
        "Strict verification on empty ledger must fail"
    );
    let stderr = String::from_utf8_lossy(&out_strict.stderr);
    assert!(
        stderr.contains("Strict verification failed"),
        "Expected strict failure in stderr: {}",
        stderr
    );
}

#[test]
fn test_git_hook_verify_intact_chain_and_slsa_export() {
    let dir = TempDir::new("intact_chain_test");
    let axiom_dir = dir.path().join(".axiom");
    std::fs::create_dir_all(&axiom_dir).expect("create .axiom dir");

    // Create 2 chained records
    let r1 = ProvenanceAttestation::generate(axiom_proto::NewAttestation {
        parent_merkle_root: "root_parent_0",
        commit_merkle_root: "root_commit_1",
        agent_identity: "agent_alpha",
        prompt: "prompt 1",
        symbol_path: "auth::validate",
        ctop_task_id: "task_1",
        verified_by: "sandbox",
        verification_detail: "assert passed",
        previous_seal: "",
    });

    let r2 = ProvenanceAttestation::generate(axiom_proto::NewAttestation {
        parent_merkle_root: "root_commit_1",
        commit_merkle_root: "root_commit_2",
        agent_identity: "agent_beta",
        prompt: "prompt 2",
        symbol_path: "auth::token",
        ctop_task_id: "task_2",
        verified_by: "sandbox",
        verification_detail: "assert passed",
        previous_seal: &r1.seal,
    });

    let records = vec![r1, r2];
    let ledger_json = serde_json::to_string_pretty(&records).unwrap();
    std::fs::write(axiom_dir.join("attestations.json"), ledger_json).unwrap();

    let slsa_out = dir.path().join("slsa_gate_output.json");

    let out_verify = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .current_dir(dir.path())
        .args([
            "git-hook",
            "--verify",
            "--strict",
            "--slsa",
            slsa_out.to_str().unwrap(),
        ])
        .output()
        .expect("run git-hook --verify");

    assert!(
        out_verify.status.success(),
        "Verification must succeed on intact chain: {}",
        String::from_utf8_lossy(&out_verify.stderr)
    );
    let stdout = String::from_utf8_lossy(&out_verify.stdout);
    assert!(
        stdout.contains("Verified 2 cryptographic attestation seal(s) in unbroken ledger chain")
    );
    assert!(stdout.contains("Exported 2 SLSA provenance statement(s)"));

    assert!(slsa_out.exists(), "SLSA provenance file must be created");
    let slsa_content = std::fs::read_to_string(&slsa_out).unwrap();
    let slsa_parsed: serde_json::Value = serde_json::from_str(&slsa_content).unwrap();
    assert_eq!(slsa_parsed.as_array().unwrap().len(), 2);
}

#[test]
fn test_git_hook_verify_tampered_ledger_fails() {
    let dir = TempDir::new("tampered_ledger_test");
    let axiom_dir = dir.path().join(".axiom");
    std::fs::create_dir_all(&axiom_dir).expect("create .axiom dir");

    // Create 2 records with broken link
    let r1 = ProvenanceAttestation::generate(axiom_proto::NewAttestation {
        parent_merkle_root: "root_parent_0",
        commit_merkle_root: "root_commit_1",
        agent_identity: "agent_alpha",
        prompt: "prompt 1",
        symbol_path: "auth::validate",
        ctop_task_id: "task_1",
        verified_by: "sandbox",
        verification_detail: "assert passed",
        previous_seal: "",
    });

    let mut r2 = ProvenanceAttestation::generate(axiom_proto::NewAttestation {
        parent_merkle_root: "root_commit_1",
        commit_merkle_root: "root_commit_2",
        agent_identity: "agent_beta",
        prompt: "prompt 2",
        symbol_path: "auth::token",
        ctop_task_id: "task_2",
        verified_by: "sandbox",
        verification_detail: "assert passed",
        previous_seal: &r1.seal,
    });
    // Deliberately corrupt the predecessor link
    r2.previous_seal = "blake3:tampered_predecessor_hash_invalid".to_string();

    let records = vec![r1, r2];
    let ledger_json = serde_json::to_string_pretty(&records).unwrap();
    std::fs::write(axiom_dir.join("attestations.json"), ledger_json).unwrap();

    let out_verify = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .current_dir(dir.path())
        .args(["git-hook", "--verify"])
        .output()
        .expect("run git-hook --verify");

    assert!(
        !out_verify.status.success(),
        "Tampered chain must be rejected with failure"
    );
    let stderr = String::from_utf8_lossy(&out_verify.stderr);
    assert!(
        stderr.contains("Attestation ledger chain verification failed"),
        "Expected chain verification error: {}",
        stderr
    );
}

#[test]
fn test_git_hook_verify_trusted_key_validation() {
    let dir = TempDir::new("trusted_key_gate_test");
    let key_file = dir.path().join("test_signer.sec");
    let pub_file = dir.path().join("test_signer.pub");

    // 1. Generate keypair using axiom keygen
    let out_keygen = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .args(["keygen", "--out", key_file.to_str().unwrap()])
        .output()
        .expect("run keygen");
    assert!(out_keygen.status.success());
    assert!(pub_file.exists());

    let priv_hex = std::fs::read_to_string(&key_file).unwrap();
    let pub_hex = std::fs::read_to_string(&pub_file).unwrap();

    let axiom_dir = dir.path().join(".axiom");
    std::fs::create_dir_all(&axiom_dir).expect("create .axiom dir");

    let mut r1 = ProvenanceAttestation::generate(axiom_proto::NewAttestation {
        parent_merkle_root: "root_0",
        commit_merkle_root: "root_1",
        agent_identity: "agent_alpha",
        prompt: "prompt 1",
        symbol_path: "auth::validate",
        ctop_task_id: "task_1",
        verified_by: "sandbox",
        verification_detail: "assert passed",
        previous_seal: "",
    });

    r1.sign_with("auth::validate", "prompt 1", &priv_hex)
        .unwrap();

    let records = vec![r1];
    let ledger_json = serde_json::to_string_pretty(&records).unwrap();
    std::fs::write(axiom_dir.join("attestations.json"), ledger_json).unwrap();

    // Verify with matching trusted key -> SUCCESS
    let out_valid = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .current_dir(dir.path())
        .args([
            "git-hook",
            "--verify",
            "--strict",
            "--trusted-key",
            pub_hex.trim(),
        ])
        .output()
        .expect("run git-hook --verify with trusted key");

    assert!(
        out_valid.status.success(),
        "Must pass when trusted key matches: {}",
        String::from_utf8_lossy(&out_valid.stderr)
    );

    // Verify with mismatched trusted key -> FAILURE
    let fake_key = "0000000000000000000000000000000000000000000000000000000000000000";
    let out_mismatch = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .current_dir(dir.path())
        .args([
            "git-hook",
            "--verify",
            "--strict",
            "--trusted-key",
            fake_key,
        ])
        .output()
        .expect("run git-hook --verify with mismatched key");

    assert!(
        !out_mismatch.status.success(),
        "Must fail when trusted key does not match"
    );
    let stderr = String::from_utf8_lossy(&out_mismatch.stderr);
    assert!(
        stderr.contains("signer mismatch"),
        "Expected signer mismatch: {}",
        stderr
    );
}

/// Whoever can add a file could name it like the key that is trusted, and put their own in
/// it: a value was read as a file whenever there was one.
#[test]
fn a_file_with_the_name_of_the_trusted_key_is_not_that_key() {
    let dir = TempDir::new("shadow");
    let (_, trusted) = axiom_proto::signing::generate_keypair();
    let (own, own_public) = axiom_proto::signing::generate_keypair();
    let mut records = chain(1);
    records[0]
        .sign_with("auth::step_0", "prompt", &own)
        .unwrap();
    write_ledger(dir.path(), &records);
    std::fs::write(dir.path().join(&trusted), &own_public).unwrap();
    let verify = |key: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .current_dir(dir.path())
            .args(["verify", "--symbol", "auth::step_0", "--prompt", "prompt"])
            .args(["--trusted-key", key])
            .output()
            .expect("run verify");
        out.status.success()
    };
    let (ok, said) = gate(dir.path(), &["--trusted-key", &trusted]);
    assert!(!ok && said.contains("signer mismatch"), "{said}");
    assert!(!verify(&trusted));

    // A file is given by its path, and has to hold a key.
    std::fs::write(dir.path().join("agent.pub"), format!("{own_public}\n")).unwrap();
    let (ok, said) = gate(dir.path(), &["--trusted-key", "agent.pub"]);
    assert!(ok, "{said}");
    assert!(verify("agent.pub"));
    std::fs::write(dir.path().join("agent.pub"), "").unwrap();
    for no_key in ["agent.pub", "nosuch.pub"] {
        let (ok, said) = gate(dir.path(), &["--trusted-key", no_key]);
        assert!(!ok && said.contains(no_key), "{said}");
        assert!(!verify(no_key));
    }
}

/// The hook compared the key a record names with the one it was given, and said
/// that it had verified the signatures. The key is public, so anybody can name it.
#[test]
fn a_record_that_only_names_the_trusted_key_is_refused() {
    let dir = TempDir::new("forged_signer");
    let ledger = dir.path().join(".axiom/attestations.json");
    std::fs::create_dir_all(ledger.parent().unwrap()).unwrap();
    let (key, public) = axiom_proto::signing::generate_keypair();
    let record = |previous: &str, detail: &str| {
        ProvenanceAttestation::generate(axiom_proto::NewAttestation {
            parent_merkle_root: "root_0",
            commit_merkle_root: "root_1",
            agent_identity: "agent",
            prompt: "prompt",
            symbol_path: "auth::validate",
            ctop_task_id: "task",
            verified_by: "reported",
            verification_detail: detail,
            previous_seal: previous,
        })
    };
    let signed = |previous: &str| {
        let mut record = record(previous, "cargo test");
        record.sign_with("auth::validate", "prompt", &key).unwrap();
        record
    };
    let hook = |records: &[ProvenanceAttestation], public: &str| {
        std::fs::write(&ledger, serde_json::to_string(records).unwrap()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .current_dir(dir.path())
            .args(["git-hook", "--verify", "--trusted-key", public])
            .output()
            .expect("run git-hook");
        let text = [out.stdout, out.stderr].concat();
        (
            out.status.success(),
            String::from_utf8_lossy(&text).into_owned(),
        )
    };

    let genuine = signed("");
    let (ok, said) = hook(std::slice::from_ref(&genuine), &public);
    assert!(ok && said.contains("signatures of 1 record"), "{said}");

    let mut forged = record("", "a check nobody ran");
    forged.public_key = public.clone();
    forged.signature = genuine.signature.clone();
    let mut edited = genuine.clone();
    edited.verified_by = "sandbox".into();
    // An edited record passed off as one that cannot be checked.
    let mut older = edited.clone();
    older.seal = older.seal.replace("_v2_", "_");
    for records in [
        vec![forged],
        vec![edited],
        vec![older.clone()],
        vec![genuine.clone(), {
            older.previous_seal = genuine.seal.clone();
            older
        }],
    ] {
        let (ok, said) = hook(&records, &public);
        assert!(!ok, "{records:?}\n{said}");
    }
}

/// What nobody checked is not passed on as checked.
#[test]
fn a_record_that_was_not_checked_is_not_exported_or_let_through_a_strict_gate() {
    let dir = TempDir::new("old_ledger");
    let ledger = dir.path().join(".axiom/attestations.json");
    std::fs::create_dir_all(ledger.parent().unwrap()).unwrap();
    let old = include_str!("../../axiom-proto/tests/fixtures/ledger_v1.jsonl");
    let last: ProvenanceAttestation = serde_json::from_str(old.lines().last().unwrap()).unwrap();
    let new = ProvenanceAttestation::generate(axiom_proto::NewAttestation {
        parent_merkle_root: "root_0",
        commit_merkle_root: "root_1",
        agent_identity: "agent",
        prompt: "prompt",
        symbol_path: "auth::validate",
        ctop_task_id: "task",
        verified_by: "reported",
        verification_detail: "cargo test",
        previous_seal: &last.seal,
    });
    let line = serde_json::to_string(&new).unwrap();
    std::fs::write(&ledger, format!("{old}{line}\n")).unwrap();
    let hook = |strict: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
            .current_dir(dir.path())
            .args(["git-hook", "--verify", "--slsa", "slsa.json"])
            .args(strict)
            .output()
            .expect("run git-hook");
        let text = [out.stdout, out.stderr].concat();
        (
            out.status.success(),
            String::from_utf8_lossy(&text).into_owned(),
        )
    };

    // The key is the one the last old record names.
    for gate in [&["--strict"][..], &["--trusted-key", &last.public_key]] {
        let (ok, said) = hook(gate);
        assert!(
            !ok && said.contains("2 record(s) cannot be checked"),
            "{said}"
        );
        assert!(!dir.path().join("slsa.json").exists());
    }

    let (ok, said) = hook(&[]);
    assert!(ok, "{said}");
    assert!(said.contains("Verified 1 cryptographic"), "{said}");
    assert!(said.contains("Not checked: 2"), "{said}");
    let exported = std::fs::read_to_string(dir.path().join("slsa.json")).unwrap();
    let exported: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(exported.as_array().unwrap().len(), 1);
    assert_eq!(exported[0]["subject"][0]["name"], "auth::validate");
}

/// A chain of records that this test wrote, in a workspace of its own.
fn chain(n: usize) -> Vec<ProvenanceAttestation> {
    let mut records: Vec<ProvenanceAttestation> = Vec::new();
    for i in 0..n {
        let previous = records.last().map_or("", |r| &r.seal).to_string();
        records.push(ProvenanceAttestation::generate(
            axiom_proto::NewAttestation {
                parent_merkle_root: "root_0",
                commit_merkle_root: "root_1",
                agent_identity: "agent",
                prompt: "prompt",
                symbol_path: &format!("auth::step_{i}"),
                ctop_task_id: "task",
                verified_by: "reported",
                verification_detail: "cargo test",
                previous_seal: &previous,
            },
        ));
    }
    records
}

fn write_ledger(workspace: &Path, records: &[ProvenanceAttestation]) {
    std::fs::create_dir_all(workspace.join(".axiom")).unwrap();
    let lines: Vec<String> = records
        .iter()
        .map(|r| serde_json::to_string(r).unwrap() + "\n")
        .collect();
    std::fs::write(workspace.join(".axiom/attestations.json"), lines.concat()).unwrap();
}

/// Whether the gate passed in this directory, and what it said.
fn gate(dir: &Path, more: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .current_dir(dir)
        .args(["git-hook", "--verify"])
        .args(more)
        .output()
        .expect("run git-hook");
    let text = [out.stdout, out.stderr].concat();
    let text = String::from_utf8_lossy(&text).into_owned();
    (out.status.success(), text)
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .output()
        .expect("run git");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {said}");
}

/// Nothing in a ledger points at its last record, so what is left when that is removed is
/// a whole chain. The commit before has the ledger as it was (#140).
#[test]
fn records_that_an_earlier_commit_has_cannot_be_removed() {
    let dir = TempDir::new("truncated");
    let root = dir.path();
    let records = chain(3);
    git(root, &["init", "-q"]);
    write_ledger(root, &records[..1]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "one"]);
    write_ledger(root, &records);
    let (ok, said) = gate(root, &["--strict"]);
    assert!(
        ok && said.contains("holds all 1 record(s) of HEAD"),
        "{said}"
    );
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "three"]);

    write_ledger(root, &records[..2]);
    let (ok, said) = gate(root, &[]);
    assert!(!ok && said.contains("auth::step_2"), "{said}");
    // A gate in CI has the ledger it checks in HEAD, and is told what to compare with.
    let (ok, said) = gate(root, &["--since", "HEAD^"]);
    assert!(
        ok && said.contains("holds all 1 record(s) of HEAD^"),
        "{said}"
    );

    // Another chain is not this one, and neither is none.
    for instead in [&chain(4)[..], &[]] {
        write_ledger(root, instead);
        let (ok, said) = gate(root, &[]);
        assert!(!ok && said.contains("auth::step_0"), "{said}");
    }
    std::fs::remove_file(root.join(".axiom/attestations.json")).unwrap();
    std::fs::write(root.join(".axiom/index.json"), "").unwrap();
    let (ok, said) = gate(root, &[]);
    assert!(!ok && said.contains("auth::step_0"), "{said}");

    std::fs::remove_dir_all(root.join(".axiom")).unwrap();
    let (ok, said) = gate(root, &[]);
    assert!(!ok && said.contains("auth::step_0"), "{said}");

    // One that is as it was committed shows nothing about what it was before.
    write_ledger(root, &records);
    let (ok, said) = gate(root, &["--strict"]);
    assert!(ok && said.contains("is the one in HEAD"), "{said}");
    // Asked for what cannot be had, it does not pass without it.
    for rev in ["nosuch", "--all"] {
        let (ok, said) = gate(root, &[&format!("--since={rev}")]);
        assert!(!ok && said.contains(rev), "{said}");
    }
    // Nor is a repository that cannot be read one without a ledger.
    std::fs::write(root.join(".git/HEAD"), "nonsense").unwrap();
    let (ok, said) = gate(root, &["--strict"]);
    assert!(!ok && said.contains("git"), "{said}");
}

/// The revision has the ledger under its name. A link in that place leads to another file,
/// of which the revision may know nothing.
#[cfg(unix)]
#[test]
fn a_link_does_not_stand_in_for_the_ledger() {
    let dir = TempDir::new("link");
    let root = dir.path();
    let records = chain(2);
    git(root, &["init", "-q"]);
    write_ledger(root, &records);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "two"]);
    std::fs::rename(root.join(".axiom"), root.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink("elsewhere", root.join(".axiom")).unwrap();
    let cut = serde_json::to_string(&records[0]).unwrap();
    std::fs::write(root.join("elsewhere/attestations.json"), cut).unwrap();
    let (ok, said) = gate(root, &[]);
    assert!(!ok && said.contains("auth::step_1"), "{said}");

    // Once the link is committed, the revision has no ledger to compare with.
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "link"]);
    let (ok, said) = gate(root, &[]);
    assert!(
        !ok && said.contains("behind a link or a submodule"),
        "{said}"
    );
}

/// Where names differ by more than their case, git does not find a ledger that the system
/// opens.
#[test]
fn a_ledger_under_another_case_is_not_one_that_is_not_there() {
    for (from, to) in [
        ("part", "Part"),
        ("part/.axiom", "part/.Axiom"),
        (
            "part/.axiom/attestations.json",
            "part/.axiom/Attestations.json",
        ),
        // HFS+ passes over this one.
        ("part/.axiom", "part/.ax\u{200c}iom"),
    ] {
        let dir = TempDir::new("case");
        let root = dir.path();
        let part = root.join("part");
        git(root, &["init", "-q"]);
        write_ledger(&part, &chain(2));
        std::fs::rename(root.join(from), root.join(to)).unwrap();
        git(root, &["-c", "core.ignorecase=false", "add", "-A"]);
        git(root, &["commit", "-q", "-m", "two"]);
        write_ledger(&part, &chain(1));
        let (ok, said) = gate(&part, &[]);
        assert!(!ok && !said.contains("Not compared"), "{said}");
    }
}

/// Nor does a repository in that place, of which the commit around it has a hash.
#[test]
fn a_submodule_does_not_stand_in_for_the_ledger() {
    let dir = TempDir::new("submodule");
    let root = dir.path();
    let inner = root.join(".axiom");
    git(root, &["init", "-q"]);
    write_ledger(root, &chain(2));
    git(&inner, &["init", "-q"]);
    git(&inner, &["add", "-A"]);
    git(&inner, &["commit", "-q", "-m", "two"]);
    git(root, &["add", ".axiom"]);
    git(root, &["commit", "-q", "-m", "around it"]);
    let (ok, said) = gate(root, &[]);
    assert!(
        !ok && said.contains("behind a link or a submodule"),
        "{said}"
    );
}

/// The change that adds the ledger is checked against a commit that has none.
#[test]
fn a_commit_from_before_the_ledger_has_no_record_to_keep() {
    let dir = TempDir::new("first");
    let root = dir.path();
    git(root, &["init", "-q"]);
    write_ledger(root, &chain(1));
    let (ok, said) = gate(root, &["--strict"]);
    assert!(ok && said.contains("no commit yet"), "{said}");
    git(root, &["commit", "-q", "--allow-empty", "-m", "none"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "one"]);
    let (ok, said) = gate(root, &["--strict", "--since", "HEAD^"]);
    assert!(ok && said.contains("HEAD^ has no ledger"), "{said}");
}

/// Git tells the hook of a linked worktree where the repository is, and what asks git from
/// another directory with that is told that the file is not there.
#[test]
fn the_hook_of_a_linked_worktree_compares_as_well() {
    let dir = TempDir::new("worktree");
    let main = dir.path().join("main");
    let linked = dir.path().join("linked");
    let records = chain(2);
    write_ledger(&main, &records);
    git(&main, &["init", "-q"]);
    git(&main, &["add", "-A"]);
    git(&main, &["commit", "-q", "-m", "two"]);
    let axiom = env!("CARGO_BIN_EXE_axiom").replace('\\', "/");
    let hook = main.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\n'{axiom}' git-hook --verify\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(&main, &["worktree", "add", "-q", "../linked"]);

    write_ledger(&linked, &records[..1]);
    let out = Command::new("git")
        .current_dir(&linked)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "commit", "-aqm", "one"])
        .output()
        .expect("run git");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && said.contains("auth::step_1"),
        "{said}"
    );
}

/// The hook of a repository that ignores its ledger, or of none, has nothing to compare
/// with. It goes on and does not say that it compared.
#[test]
fn a_ledger_that_is_in_no_commit_is_not_said_to_be_compared() {
    let dir = TempDir::new("uncommitted");
    let root = dir.path();
    write_ledger(root, &chain(2));
    let (ok, said) = gate(root, &["--strict"]);
    assert!(
        ok && said.contains("Not compared with an earlier"),
        "{said}"
    );
    git(root, &["init", "-q"]);
    std::fs::write(root.join(".gitignore"), ".axiom/\n").unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "none"]);
    let (ok, said) = gate(root, &["--strict"]);
    assert!(
        ok && said.contains("Not compared with an earlier"),
        "{said}"
    );
}

/// Without git, the newest seal has to be kept somewhere else.
#[test]
fn a_seal_that_was_the_newest_once_has_to_be_there() {
    let dir = TempDir::new("head");
    let root = dir.path();
    let records = chain(3);
    write_ledger(root, &records[..2]);
    let (ok, said) = gate(root, &[]);
    let line = format!("Newest seal: {}", records[1].seal);
    assert!(ok && said.contains(&line), "{said}");

    let expect = ["--expect-head", records[1].seal.as_str()];
    write_ledger(root, &records);
    let (ok, said) = gate(root, &expect);
    assert!(ok, "{said}");
    for cut in [&records[..1], &[]] {
        write_ledger(root, cut);
        let (ok, said) = gate(root, &expect);
        assert!(!ok && said.contains(&records[1].seal), "{said}");
    }
}

/// The gate read the ledger beside the nearest index, so a damaged one in a workspace that
/// was never scanned was passed over for that of the directory around it (#141).
#[test]
fn the_ledger_that_is_checked_is_the_nearest() {
    let dir = TempDir::new("nested");
    let outer = dir.path();
    let inner = outer.join("inner");
    write_ledger(outer, &chain(2));
    std::fs::write(outer.join(".axiom/index.json"), "").unwrap();
    write_ledger(&inner, &chain(3)[1..]);
    let (ok, said) = gate(&inner, &["--strict"]);
    assert!(!ok && said.contains("starts mid-way"), "{said}");

    // One that passes says which it was.
    write_ledger(&inner, &chain(3));
    let (ok, said) = gate(&inner, &["--strict"]);
    let path = Path::new("inner").join(".axiom").join("attestations.json");
    assert!(ok && said.contains(path.to_str().unwrap()), "{said}");
    assert!(said.contains("Verified 3"), "{said}");

    // A workspace with an index and no ledger has attested nothing. That of the directory
    // around it does not speak for it.
    std::fs::remove_file(inner.join(".axiom/attestations.json")).unwrap();
    std::fs::write(inner.join(".axiom/index.json"), "").unwrap();
    let (ok, said) = gate(&inner, &["--strict"]);
    assert!(!ok && said.contains("is empty"), "{said}");
}
