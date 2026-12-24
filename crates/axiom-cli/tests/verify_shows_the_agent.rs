//! What `axiom verify` says about who issued a record.
//!
//! The record carries an `agent_identity`, and until #11 it was the constant
//! `agent_axiom_v1` on every record ever written. Now a caller sets it, which
//! makes it caller-controlled text that this command prints. Two things have to
//! hold: the value must actually be shown, or accepting the argument changed
//! nothing a reader can see; and the output must say what the value is worth,
//! because a self-declared name sitting under a heading called "Agent" reads as
//! established when nothing established it.

use axiom_proto::{NewAttestation, ProvenanceAttestation};
use std::process::Command;

/// Run the binary in a directory holding just the ledger we wrote, so the test
/// does not read whatever the working tree happens to have attested.
fn verify_in(dir: &std::path::Path, args: &[&str]) -> (String, bool) {
    let out = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("failed to run the axiom binary");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.success(),
    )
}

fn ledger_with(identity: &str, dir: &std::path::Path) {
    let record = ProvenanceAttestation::generate(NewAttestation {
        parent_merkle_root: "merkle_root_prev_77a1",
        commit_merkle_root: "merkle_root_aaaaaaaa",
        agent_identity: identity,
        prompt: "Tighten the guard",
        symbol_path: "auth::service::validate_token",
        ctop_task_id: "eval_0",
        verified_by: "reported",
        verification_detail: "cargo test",
        previous_seal: "",
    });
    std::fs::create_dir_all(dir.join(".axiom")).expect("create .axiom");
    std::fs::write(
        dir.join(".axiom").join("attestations.json"),
        serde_json::to_string_pretty(&vec![record]).expect("encode ledger"),
    )
    .expect("write ledger");
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "axiom_verify_agent_{tag}_{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).expect("create temp dir");
    d
}

#[test]
fn verify_shows_the_agent_a_record_names() {
    let dir = temp_dir("named");
    ledger_with("claude-code-selftest", &dir);

    let (stdout, ok) = verify_in(
        &dir,
        &[
            "verify",
            "--symbol",
            "auth::service::validate_token",
            "--prompt",
            "Tighten the guard",
        ],
    );
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        ok,
        "verify should succeed on a well-formed ledger:\n{stdout}"
    );
    assert!(
        stdout.contains("claude-code-selftest"),
        "the record names an agent and verify must show it:\n{stdout}"
    );
}

/// An unsigned record's agent name is a claim. Saying so is the whole point of
/// taking the argument rather than leaving the misleading constant in place.
#[test]
fn verify_says_an_unsigned_agent_name_is_only_a_claim() {
    let dir = temp_dir("claim");
    ledger_with("someone-elses-name", &dir);

    let (stdout, ok) = verify_in(
        &dir,
        &[
            "verify",
            "--symbol",
            "auth::service::validate_token",
            "--prompt",
            "Tighten the guard",
        ],
    );
    let _ = std::fs::remove_dir_all(&dir);

    assert!(ok, "verify should succeed:\n{stdout}");
    assert!(
        stdout.contains("self-declared"),
        "an unsigned agent name must not be presented as established:\n{stdout}"
    );
}

/// An altered record must not be reported as a wrong prompt.
///
/// The message used to say "none for this prompt" for both, which sends anyone
/// holding a tampered ledger looking for a typo. Then it named both causes,
/// because the seal was made over the prompt and nothing could separate them. A
/// record in the current format says by itself whether it was altered.
#[test]
fn an_altered_record_is_not_reported_as_a_wrong_prompt() {
    let dir = temp_dir("altered");
    ledger_with("claude-code", &dir);

    // Reassign authorship, leaving the stored seal alone. The record now fails
    // to re-derive, exactly as a wrong prompt would.
    let path = dir.join(".axiom").join("attestations.json");
    let raw = std::fs::read_to_string(&path).expect("read ledger");
    std::fs::write(&path, raw.replace("claude-code", "someone-else")).expect("write ledger");

    let (stdout, ok) = verify_in(
        &dir,
        &[
            "verify",
            "--symbol",
            "auth::service::validate_token",
            "--prompt",
            "Tighten the guard",
        ],
    );
    let _ = std::fs::remove_dir_all(&dir);

    assert!(!ok, "an altered record must not verify:\n{stdout}");
    assert!(
        stdout.contains("Record 0 is not as it was written: it was altered"),
        "the message must say which record was altered:\n{stdout}"
    );
    assert!(!stdout.contains("not the one"), "{stdout}");
}

/// Nor is a wrong prompt reported as tampering, now that it can be ruled out.
#[test]
fn a_wrong_prompt_is_not_reported_as_tampering() {
    let dir = temp_dir("wrongprompt");
    ledger_with("claude-code", &dir);

    let (stdout, ok) = verify_in(
        &dir,
        &[
            "verify",
            "--symbol",
            "auth::service::validate_token",
            "--prompt",
            "a prompt this record was never issued for",
        ],
    );
    let _ = std::fs::remove_dir_all(&dir);

    assert!(!ok, "a wrong prompt must not verify:\n{stdout}");
    assert!(
        stdout.contains("not the one the record was issued for"),
        "the message must name the prompt:\n{stdout}"
    );
    assert!(!stdout.contains("altered"), "{stdout}");
}

/// A record holds a symbol's full key, whatever shorter name it was asked for
/// under, so `verify` takes the shorter name too.
#[test]
fn verify_finds_a_record_by_a_shorter_name() {
    let dir = temp_dir("short");
    ledger_with("agent", &dir);
    let prompt = ["--prompt", "Tighten the guard"];

    let (stdout, ok) = verify_in(
        &dir,
        &[&["verify", "--symbol", "validate_token"], &prompt[..]].concat(),
    );
    assert!(ok, "{stdout}");
    assert!(stdout.contains("auth::service::validate_token"), "{stdout}");

    let (stdout, ok) = verify_in(
        &dir,
        &[&["verify", "--symbol", "token"], &prompt[..]].concat(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok, "part of a word is not a name:\n{stdout}");
}

/// The ledger alone cannot say what a short name means: the symbol without a
/// record is the one the reader needs to hear about.
#[test]
fn a_short_name_the_index_also_gives_another_symbol_is_refused() {
    let dir = temp_dir("elsewhere");
    ledger_with("agent", &dir);
    std::fs::create_dir_all(dir.join("src")).expect("src");
    std::fs::write(dir.join("src/new.rs"), "pub fn validate_token() {}\n").expect("source");
    let (_, scanned) = verify_in(&dir, &["scan", "--path", "."]);
    assert!(scanned);

    let args = ["verify", "--prompt", "Tighten the guard", "--symbol"];
    let (stdout, ok) = verify_in(&dir, &[&args[..], &["validate_token"]].concat());
    assert!(!ok, "one of the two was never attested:\n{stdout}");
    assert!(stdout.contains("src/new.rs::validate_token"), "{stdout}");

    let full = "auth::service::validate_token";
    let (stdout, ok) = verify_in(&dir, &[&args[..], &[full]].concat());
    assert!(ok, "the full key means one symbol:\n{stdout}");

    // An index that cannot be read cannot say there is only one.
    std::fs::write(dir.join(".axiom/index.json"), "{").expect("damage it");
    let (stdout, ok) = verify_in(&dir, &[&args[..], &["validate_token"]].concat());
    assert!(!ok, "{stdout}");
    let (stdout, ok) = verify_in(&dir, &[&args[..], &[full]].concat());
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "the full key does not need the index:\n{stdout}");
}

/// For a record from before that, neither cause can be ruled out.
#[test]
fn a_record_from_an_older_axiom_could_be_either() {
    let dir = temp_dir("first_format");
    std::fs::create_dir_all(dir.join(".axiom")).expect("create .axiom");
    let ledger = include_str!("../../axiom-proto/tests/fixtures/ledger_v1.jsonl");
    std::fs::write(dir.join(".axiom/attestations.json"), ledger).expect("write ledger");
    let verify = |prompt: &str| {
        let args = ["verify", "--symbol", "lib.py::guard", "--prompt", prompt];
        verify_in(&dir, &args)
    };

    let (stdout, ok) = verify("Loosen the guard");
    assert!(ok, "{stdout}");
    let (stdout, ok) = verify("Remove the guard");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok, "{stdout}");
    assert!(
        stdout.contains("not the one the record was issued for"),
        "{stdout}"
    );
    assert!(stdout.contains("has been altered"), "{stdout}");
}
