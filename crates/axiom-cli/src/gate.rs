//! `axiom git-hook --verify`: whether the ledger is what was written to it.
//!
//! The ledger answers for itself but for its end. Nothing points at the last record, so a
//! ledger that lost it is a whole chain. What it was before has to come from somewhere
//! else: the commit before, or a seal that somebody kept.

use axiom_proto::signing::fingerprint;
use axiom_proto::{ProvenanceAttestation, RecordState};
use std::path::Path;
use std::process::Command;

pub struct Options {
    pub strict: bool,
    pub trusted_key: Option<String>,
    /// The revision to compare with, or that of the last commit when it has a ledger.
    pub since: Option<String>,
    pub expect_head: Option<String>,
    pub slsa: Option<String>,
}

/// Checks the ledger and says on stdout what was checked and what was not. An error is
/// the reason not to let it through.
pub fn verify(ledger: &Path, options: &Options) -> anyhow::Result<()> {
    let records = axiom_core::mcp::load_attestations_from(ledger)?;
    println!("Ledger: {}", ledger.display());

    if let Some(seal) = &options.expect_head
        && !records.iter().any(|record| &record.seal == seal)
    {
        anyhow::bail!(
            "No record of the ledger has the seal {seal}, which was its newest. Records have been removed."
        );
    }
    match earlier(ledger, options.since.as_deref())? {
        Earlier::Ledger(rev, before) => {
            still_holds(&records, &before, &rev)?;
            if options.since.is_none() && before.len() == records.len() {
                println!(
                    "The ledger is the one in {rev}. To see whether it lost records before that, name an earlier revision with --since."
                );
            } else {
                println!("The ledger holds all {} record(s) of {rev}.", before.len());
            }
        }
        Earlier::None(why) => println!("Not compared with an earlier ledger: {why}."),
    }

    if records.is_empty() {
        let empty = format!("attestation ledger at {} is empty.", ledger.display());
        if options.strict {
            anyhow::bail!("Strict verification failed: {empty}");
        }
        eprintln!("Warning: {empty}");
        return Ok(());
    }
    axiom_proto::verify_chain(&records)
        .map_err(|e| anyhow::anyhow!("Attestation ledger chain verification failed: {e}"))?;

    let trusted_key = options.trusted_key.as_ref().map(|key| {
        std::fs::read_to_string(key)
            .unwrap_or_else(|_| key.clone())
            .trim()
            .to_string()
    });

    // Records in the first format, whose seals and signatures need their prompts. An
    // edited record can be made to look like one, so a gate that was asked for more than
    // the links stops here.
    let is_unchecked = |record: &&ProvenanceAttestation| record.state() == RecordState::NeedsPrompt;
    let unchecked = records.iter().filter(is_unchecked).count();
    if unchecked > 0 && (options.strict || trusted_key.is_some()) {
        anyhow::bail!(
            "{unchecked} record(s) cannot be checked: they are in the format of an older axiom, which needs their prompts.\n   \
             Check each with 'axiom verify --prompt', then move {} aside: the next record starts a new ledger.",
            ledger.display()
        );
    }

    if let Some(key) = &trusted_key {
        for (n, record) in records.iter().enumerate() {
            let symbol = &record.symbol_path;
            if record.signature.is_empty() {
                anyhow::bail!("Record {n} ('{symbol}') is unsigned; trusted key required.");
            }
            if &record.public_key != key {
                anyhow::bail!(
                    "Record {n} ('{symbol}') signer mismatch: expected {}, got {}.",
                    fingerprint(key),
                    fingerprint(&record.public_key)
                );
            }
        }
        println!(
            "Verified signatures of {} record(s) against trusted key {}.",
            records.len(),
            fingerprint(key)
        );
    }

    println!(
        "Verified {} cryptographic attestation seal(s) in unbroken ledger chain.",
        records.len() - unchecked
    );
    if unchecked > 0 {
        println!(
            "Not checked: {unchecked} record(s) from an older axiom, whose seals need their prompts. Only their links were."
        );
    }
    if let Some(newest) = records.last() {
        println!("Newest seal: {}", newest.seal);
    }

    if let Some(path) = &options.slsa {
        // A statement goes to somebody who sees no more than that, so it is made only of
        // what was checked.
        let statements: Vec<_> = records
            .iter()
            .filter(|record| record.state() == RecordState::Intact)
            .map(|record| record.to_slsa_statement())
            .collect();
        std::fs::write(path, serde_json::to_string_pretty(&statements)?)?;
        println!(
            "Exported {} SLSA provenance statement(s) to {path}",
            statements.len()
        );
    }
    Ok(())
}

enum Earlier {
    Ledger(String, Vec<ProvenanceAttestation>),
    /// There is none, and why.
    None(String),
}

/// The ledger as a commit has it. Most ledgers are in no commit, and that is no error. Not
/// to know whether this one is, or not to have the revision that was asked for, is.
fn earlier(ledger: &Path, since: Option<&str>) -> anyhow::Result<Earlier> {
    let rev = since.unwrap_or("HEAD");
    // It may be gone with its directory, so git is asked from the nearest one there is.
    let ledger = std::path::absolute(ledger)?;
    let Some(dir) = ledger.ancestors().skip(1).find(|dir| dir.is_dir()) else {
        anyhow::bail!("{} is in no directory", ledger.display());
    };
    let path = ledger.strip_prefix(dir)?.to_string_lossy();
    let path = format!("./{}", path.replace('\\', "/"));

    // A file in a linked worktree. A directory with nothing in it is no repository.
    let is_repository = |dir: &Path| dir.join(".git").is_file() || dir.join(".git/HEAD").exists();
    if !dir.ancestors().any(is_repository) {
        anyhow::ensure!(
            since.is_none(),
            "There is no git repository to find {rev} in."
        );
        return Ok(Earlier::None("it is in no git repository".into()));
    }
    let commit = format!("{rev}^{{commit}}");
    let commit = ["rev-parse", "--verify", "--end-of-options", &commit];
    let commit = match git(dir, &commit) {
        Ok(commit) => commit.trim().to_string(),
        Err(why) => {
            // A repository with no commit has a branch all the same.
            let is_new = since.is_none() && git(dir, &["symbolic-ref", "-q", "HEAD"]).is_ok();
            let is_new =
                is_new && git(dir, &["rev-list", "-n1", "--all"]).is_ok_and(|c| c.is_empty());
            anyhow::ensure!(is_new, "git does not know what {rev} is: {why}");
            return Ok(Earlier::None("the repository has no commit yet".into()));
        }
    };
    let listed = git(dir, &["ls-tree", "--name-only", &commit, "--", &path]);
    let listed = listed.map_err(|why| anyhow::anyhow!("git cannot read {rev}: {why}"))?;
    if listed.is_empty() {
        return Ok(Earlier::None(format!("{rev} has no ledger")));
    }
    // The bytes that were committed. `git show` may run a program that a repository names.
    let text = git(dir, &["cat-file", "blob", &format!("{commit}:{path}")]);
    let text = text.map_err(|why| anyhow::anyhow!("git cannot read {rev}: {why}"))?;
    match axiom_core::mcp::parse_attestations(&text) {
        Some(records) => Ok(Earlier::Ledger(rev.to_string(), records)),
        None => anyhow::bail!("No record can be read from the ledger in {rev}."),
    }
}

/// What git answers in `dir`, or what it says is wrong.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        // Set for a hook, and right only in the directory that the hook was started in.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_PREFIX")
        .output()
        .map_err(|e| format!("git did not start, {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(said
        .lines()
        .next()
        .unwrap_or("git gave no reason")
        .to_string())
}

fn still_holds(
    records: &[ProvenanceAttestation],
    before: &[ProvenanceAttestation],
    rev: &str,
) -> anyhow::Result<()> {
    let text = |record: &ProvenanceAttestation| serde_json::to_string(record).ok();
    for (n, was) in before.iter().enumerate() {
        if records.get(n).is_none_or(|is| text(is) != text(was)) {
            anyhow::bail!(
                "Record {n} ('{}') of the ledger in {rev} is not in this one. Records have been removed or replaced.\n   \
                 If a new ledger was started on purpose, commit it once with 'git commit --no-verify'.",
                was.symbol_path
            );
        }
    }
    Ok(())
}
