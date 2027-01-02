use crate::clashes::last_name;
use crate::resolve::Unresolved;
use crate::source_write::SourceEdit;
use anyhow::Result;
use axiom_ast::{AstIndex, SearchMode};
pub use axiom_crdt;
use axiom_crdt::TreeCrdt;
use axiom_proto::{CtopStatus, NewAttestation, ProvenanceAttestation};
use axiom_vmm::{SandboxEngine, WasiEngine};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

#[derive(Serialize, Deserialize, Debug)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    pub params: Option<Value>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

/// Where issued attestations are recorded, beside the index they describe.
/// What a record says when nobody named themselves.
///
/// Not a plausible-looking agent name. The field used to be the constant
/// `agent_axiom_v1`, which read as the claimed author sitting next to
/// `public_key` when it was the same on every record ever issued. An absent
/// answer has to look absent.
pub const UNATTRIBUTED: &str = "unattributed";

/// Longest identity accepted. The value is printed by `axiom verify`, stored in
/// the ledger and hashed into the seal, so it is bounded where it enters rather
/// than truncated at each of those.
const MAX_AGENT_IDENTITY: usize = 128;

/// What an agent is meant to do with these tools, and in what order. Returned
/// from `initialize`, which is where MCP expects a server to say so.
const INSTRUCTIONS: &str = "\
Axiom indexes a codebase into a symbol graph and answers queries against it. Files \
edited since the last call are read again before a call is answered, so a result \
is about the code as it is. When it cannot be, the answer has an index_stale \
field that says why and names the changed files.

A change to one symbol is checked like this:
1. axiom_query_symbol to read a symbol, its signature and its dependencies. A \
short name that matches several symbols comes back as candidates, not a guess.
2. axiom_get_blast_radius to list the tests that reach the symbol, so only those \
need running. An empty list means none were found in the index, not that nothing \
is affected.
3. axiom_eval_patch to compile and run a snippet in the language of the symbol's \
file. It never returns PASSED for something that did not run, and the snippet \
runs with a confined environment.
4. Either attest against that run, or run the project's own tests with \
axiom_run_tests, then axiom_attest_commit. Report a check axiom could not run \
with axiom_record_verification. A record is only issued for a check that \
happened and passed, and says whether axiom ran it or an agent reported it.

axiom_apply_mutation records a Tree-CRDT change. With write_source it changes, adds \
or deletes a symbol in its file, and keeps what other agents wrote there meanwhile. \
used_elsewhere in its answer names who uses what you changed. others_changed, in any \
answer, names what somebody else changed under code you wrote: look at each symbol in \
used_in, and ask once more before you say that you are done. \
axiom_search_regex searches source text.

While you work in a Java project that Maven builds, axiom_quick_tests runs tests without the \
build, in seconds. It is a first signal and nothing to attest.

Before a change is finished, axiom_affected_tests names every test that the whole diff \
can make fail, with the commands that run them. It says so when only a full run will do.";

/// The identity a caller asked to be recorded as, or an error naming the field.
///
/// Self-declared and unverified: axiom stores what it is told. That is honest
/// only while the value cannot claim more than it is. `axiom verify` prints the
/// record as a column of labelled lines, so an identity carrying a newline could
/// add lines of its own and show `Checked by: sandbox` above a record whose
/// `verified_by` says `reported`. Control characters are refused for that
/// reason, not for tidiness.
///
/// A present-but-not-a-string value is refused rather than read as absent:
/// silently substituting the default is the failure #11 was about, in a
/// different place.
fn agent_identity_of(args: &Value) -> Result<String, String> {
    let raw = match args.get("agent_identity") {
        None | Some(Value::Null) => return Ok(UNATTRIBUTED.to_string()),
        Some(Value::String(s)) => s,
        Some(other) => {
            return Err(format!(
                "agent_identity must be a string, got {other}. Omit it to record the change as {UNATTRIBUTED}."
            ));
        }
    };

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(UNATTRIBUTED.to_string());
    }
    if let Some(bad) = trimmed.chars().find(|c| c.is_control()) {
        return Err(format!(
            "agent_identity must be printable single-line text; it is shown as one line by `axiom verify`, and {bad:?} would let a record add lines of its own"
        ));
    }
    if trimmed.chars().count() > MAX_AGENT_IDENTITY {
        return Err(format!(
            "agent_identity is limited to {MAX_AGENT_IDENTITY} characters, got {}",
            trimmed.chars().count()
        ));
    }
    Ok(trimmed.to_string())
}

/// The `.axiom` directory for the workspace the working directory sits in.
///
/// Walks up for an existing `.axiom`, so `axiom verify` run from a subdirectory
/// reads the same ledger the server, which discovers its index the same way,
/// writes. Falls back to `<cwd>/.axiom` when none is found, which is where a
/// first `axiom scan` will create one.
pub fn find_axiom_dir() -> PathBuf {
    let here = std::env::current_dir().unwrap_or_default();
    let nearest = workspace_around(&here, |dir| dir.join(".axiom").is_dir());
    nearest.unwrap_or_default().join(".axiom")
}

/// The nearest directory from `here` upwards that `is_workspace`, if it is one for `here`.
///
/// It is not where a scan of it does not come by: in a git worktree in a directory of the
/// repository, or in a clone that the repository ignores. Everything known up there is about
/// other files, and a server in an agent's worktree that went by it wrote what the agent
/// changed into the main checkout.
pub(crate) fn workspace_around(
    here: &std::path::Path,
    is_workspace: impl Fn(&std::path::Path) -> bool,
) -> Option<PathBuf> {
    let found = here.ancestors().find(|dir| is_workspace(dir))?;
    let own = here.ancestors().find(|dir| dir.join(".git").exists());
    let is_for_here =
        own.is_none_or(|own| found.starts_with(own) || axiom_ast::goes_into(found, own));
    is_for_here.then(|| found.to_path_buf())
}

/// The ledger of the workspace around the working directory: the nearest `.axiom` with a
/// ledger or an index in it. One with an index and no ledger has attested nothing, and the
/// ledger of a directory further out does not speak for it.
pub fn attestation_ledger_path() -> PathBuf {
    let here = std::env::current_dir().unwrap_or_default();
    let nearest = workspace_around(&here, |dir| {
        let holds = |name: &str| dir.join(name).is_file();
        holds(".axiom/attestations.json") || holds(".axiom/index.json")
    });
    let dir = nearest.map_or_else(find_axiom_dir, |dir| dir.join(".axiom"));
    dir.join("attestations.json")
}

/// Every attestation issued so far. A missing ledger is an empty one: nothing
/// has been attested yet, which is different from failing to read it.
pub fn load_attestations() -> Result<Vec<ProvenanceAttestation>> {
    load_attestations_from(&attestation_ledger_path())
}

/// As above, from an explicit ledger. Kept separate so a caller that must not
/// touch the working directory, a test above all, can point somewhere else.
pub fn load_attestations_from(path: &std::path::Path) -> Result<Vec<ProvenanceAttestation>> {
    read_log(path)
}

/// The records in the text of a ledger, or `None` when it has content and no record can be
/// read from it.
pub fn parse_attestations(text: &str) -> Option<Vec<ProvenanceAttestation>> {
    let records = parse_records(text)?;
    (!records.is_empty() || text.trim().is_empty()).then_some(records)
}

/// Every record in a log another process may be appending to. A missing or blank
/// file is an empty log. One with content that yields no record is damaged, and
/// is an error rather than an empty log, because the callers go on to write.
///
/// What is read is judged by itself, a few times over: a torn append is whole a
/// moment later. The file must not be looked for in one step and read in the next.
/// The first record of another agent can arrive between the two, and a log that
/// was missing and then had content was taken for a damaged one.
fn read_log<T: DeserializeOwned>(path: &std::path::Path) -> Result<Vec<T>> {
    let mut attempt = 0;
    loop {
        let why = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => format!("could not be read: {e}"),
            Ok(raw) => match parse_records::<T>(&raw) {
                Some(records) if !records.is_empty() || raw.trim().is_empty() => {
                    return Ok(records);
                }
                _ => "exists but no records could be read from it. Restore it, or move it aside to start a new one."
                    .to_string(),
            },
        };
        attempt += 1;
        if attempt > 5 {
            anyhow::bail!("{path:?} {why}");
        }
        std::thread::sleep(std::time::Duration::from_millis(2 * attempt));
    }
}

/// Parse a record file that is either a JSON array (the format these files used
/// to be written whole in) or JSONL, one record per line (the append-only
/// format now). A blank or trailing line, and a final line torn by a crash
/// mid-append, are skipped rather than failing the read.
fn parse_records<T: DeserializeOwned>(raw: &str) -> Option<Vec<T>> {
    if raw.trim().is_empty() {
        return Some(Vec::new());
    }
    if raw.trim_start().starts_with('[') {
        // A whole-file array. A rename-over write is atomic, so a reader sees
        // the old array or the new one; a parse failure here means a genuinely
        // malformed file, which the caller retries or reports.
        return serde_json::from_str(raw).ok();
    }
    // JSONL. Only the last line can be torn, because appends add at the end, so
    // a line that does not parse is dropped rather than the whole file lost.
    Some(
        raw.lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| serde_json::from_str::<T>(l).ok())
            .collect(),
    )
}

/// Does this file still hold a whole-file JSON array, the pre-JSONL format?
fn is_array_format(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path)
        .map(|raw| raw.trim_start().starts_with('['))
        .unwrap_or(false)
}

/// Append one record as a JSONL line, migrating an array-format file to lines
/// first so the result is never half array and half lines.
///
/// The append is not a rename-over-whole-file, so it does not rewrite every
/// record on every write, which was O(n) per append and O(n^2) over a session.
/// The cost is that a crash mid-append can leave a torn final line, which the
/// loaders skip, and which is closed off here first: appended to, it would take
/// this record with it. Callers hold the index lock across the read-check-append, so
/// two agents do not interleave.
pub(crate) fn append_record<T: Serialize + DeserializeOwned>(
    path: &std::path::Path,
    record: &T,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if path.exists() && is_array_format(path) {
        let existing: Vec<T> = read_log(path).map_err(std::io::Error::other)?;
        let mut buf = String::new();
        for r in &existing {
            buf.push_str(&serde_json::to_string(r).map_err(std::io::Error::other)?);
            buf.push('\n');
        }
        axiom_ast::write_atomically(path, buf.as_bytes())?;
    }
    let mut line = serde_json::to_string(record).map_err(std::io::Error::other)?;
    line.push('\n');
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    if file.metadata()?.len() > 0 {
        let mut last = [0u8];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            line.insert(0, '\n');
        }
    }
    file.write_all(line.as_bytes())?;
    file.flush()?;
    Ok(())
}

/// Append one attestation to the ledger, refusing any record that does not
/// chain onto the current tail.
pub fn append_attestation(attestation: &ProvenanceAttestation) -> Result<()> {
    append_attestation_to(&attestation_ledger_path(), attestation)
}

/// Append one attestation, refusing any record that does not chain onto the
/// current tail of `path`.
///
/// The check is not a formality. `seal` is a digest *over* `previous_seal`, so
/// a record cannot be re-linked after it is generated: fixing up the field
/// would invalidate the seal and any signature covering it. The link therefore
/// has to be chosen when the record is built, and the only way to choose it
/// correctly is to read the tail under the same lock that will do the write.
///
/// Appending a record built against a different tail leaves a ledger that
/// `verify_chain` rejects from then on, and nothing about the failure points
/// back at the append that caused it. Refusing here turns that silent, permanent
/// corruption into an error at the call that is wrong.
pub fn append_attestation_to(
    path: &std::path::Path,
    attestation: &ProvenanceAttestation,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Read-modify-write, so two agents appending at once would otherwise drop
    // one of the records. The lock makes the sequence atomic, and it has to
    // cover the link check too: a tail read before the lock can be stale by the
    // time the write happens.
    let _lock = axiom_ast::IndexLock::acquire(path)?;
    let all = load_attestations_from(path)?;

    let tail = all.last().map(|a| a.seal.as_str()).unwrap_or("");
    if attestation.previous_seal != tail {
        anyhow::bail!(
            "this record does not chain onto the ledger: it names predecessor {},              but the ledger currently ends at {}. Build the record against the tail              read under the ledger lock; the seal covers previous_seal, so it cannot              be corrected afterwards.",
            if attestation.previous_seal.is_empty() {
                "(none)"
            } else {
                &attestation.previous_seal
            },
            if tail.is_empty() { "(empty)" } else { tail },
        );
    }

    append_record(path, attestation)?;
    Ok(())
}

/// Append a record without checking that it chains, for tests that need to put
/// a ledger into a state a correct caller could not produce.
///
/// Real tampering happens by writing the file, not by calling this crate, so a
/// test that simulates an attacker has to be able to bypass the check the same
/// way an attacker does.
#[doc(hidden)]
pub fn append_attestation_unlinked_to(
    path: &std::path::Path,
    attestation: &ProvenanceAttestation,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _lock = axiom_ast::IndexLock::acquire(path)?;
    append_record(path, attestation)?;
    Ok(())
}

/// Where the signing key comes from, if anywhere.
///
/// `AXIOM_SIGNING_KEY` holds the key itself; `AXIOM_SIGNING_KEY_FILE` names a
/// file holding it. Neither defaults to anywhere inside the workspace, and that
/// is deliberate. The threat a signature addresses is someone who can write
/// `.axiom/attestations.json`, and a key stored beside that file is readable by
/// the same person, so it would prove nothing the digest did not already.
///
/// With no key configured, records are still written and still tamper-evident
/// through `seal`. They are simply anonymous, and say so.
/// How long `axiom_run_tests` lets a suite run before killing it. A test suite
/// is slower than a snippet, so this is minutes by default, separate from the
/// evaluator's `AXIOM_EVAL_TIMEOUT_SECS`.
pub fn test_timeout() -> std::time::Duration {
    std::env::var("AXIOM_TEST_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map(std::time::Duration::from_secs)
        .unwrap_or(std::time::Duration::from_secs(600))
}

pub fn configured_signing_key() -> Option<String> {
    if let Ok(key) = std::env::var("AXIOM_SIGNING_KEY")
        && !key.trim().is_empty()
    {
        return Some(key.trim().to_string());
    }
    if let Ok(path) = std::env::var("AXIOM_SIGNING_KEY_FILE")
        && let Ok(contents) = std::fs::read_to_string(&path)
        && !contents.trim().is_empty()
    {
        return Some(contents.trim().to_string());
    }
    None
}

/// Name a JSON value's type, for an error a caller can act on.
fn json_type_of(value: &Value) -> &'static str {
    match value {
        Value::Number(_) => "a number",
        Value::Bool(_) => "a boolean",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
        Value::Null => "null",
        Value::String(_) => "a string",
    }
}

/// Read a required string argument, or say why it is unusable.
///
/// Defaulting a missing argument to "" turned a malformed request into a lookup
/// for the empty string, which used to match every symbol.
pub(crate) fn required_str<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    match args.get(name) {
        None => Err(format!("{name} is required")),
        Some(Value::String(s)) if s.trim().is_empty() => Err(format!("{name} must not be blank")),
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(other) => Err(format!(
            "{name} must be a string, got {}",
            json_type_of(other)
        )),
    }
}

/// The first of these names, and how many more there are.
fn first_of(mut names: Vec<String>) -> Value {
    const SHOWN: usize = 20;
    let more = names.len().saturating_sub(SHOWN);
    names.truncate(SHOWN);
    names.extend((more > 0).then(|| format!("and {more} more")));
    json!(names)
}

/// Read a required argument that is stored and later shown as one line.
///
/// `axiom verify` prints a record as a column of labelled lines, so a name with
/// a newline in it could add a `Checked by: sandbox` line of its own.
fn required_line<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    let line = required_str(args, name)?;
    match line.chars().find(|c| c.is_control()) {
        Some(bad) => Err(format!(
            "{name} must be a single printable line; it contains {bad:?}"
        )),
        None => Ok(line),
    }
}

/// A command as the one line a record shows it on. Escaped and not refused,
/// because a command of several lines is a command that runs.
pub(crate) fn on_one_line(command: &str) -> String {
    let mut line = String::with_capacity(command.len());
    for c in command.trim().chars() {
        if c.is_control() {
            line.extend(c.escape_default());
        } else {
            line.push(c);
        }
    }
    line
}

/// Whether a file was written after `moment`, or cannot be asked.
fn changed_after(file: &str, moment: std::time::SystemTime) -> bool {
    std::fs::metadata(file)
        .and_then(|meta| meta.modified())
        .map_or(true, |written| written > moment)
}

/// Read an optional count, distinguishing "absent" from "present and unusable".
///
/// The distinction is the whole point. `as_u64()` returns `None` for a negative
/// number, a float and a string alike, so `.and_then(|v| v.as_u64())
/// .unwrap_or(default)` gave a caller who asked for `max_depth: -1` the
/// depth-1 answer with nothing in the reply saying the question had been
/// rewritten. An absent argument still takes its default; that is what a
/// default is for.
fn optional_count(args: &Value, name: &str, default: usize) -> Result<usize, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(n)) => match n.as_u64() {
            Some(v) => Ok(v as usize),
            None => Err(format!(
                "{name} must be a whole number of zero or more, got {n}"
            )),
        },
        Some(other) => Err(format!(
            "{name} must be a whole number of zero or more, got {}",
            json_type_of(other)
        )),
    }
}

/// Read an optional flag, refusing anything that is not a boolean.
///
/// `"true"` is a string, and `as_bool()` reads it as absent, so a caller who
/// quoted the value was silently given the default and the opposite behaviour.
pub(crate) fn optional_flag(args: &Value, name: &str, default: bool) -> Result<bool, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(other) => Err(format!(
            "{name} must be true or false, got {}",
            json_type_of(other)
        )),
    }
}

/// Where the Tree-CRDT operation log lives, beside the index it describes.
pub fn crdt_op_log_path() -> PathBuf {
    find_axiom_dir().join("crdt_ops.json")
}

/// Every operation recorded so far.
pub fn load_crdt_ops(path: &std::path::Path) -> Result<Vec<axiom_crdt::TreeOp>> {
    read_log(path)
}

/// Append one operation.
pub fn append_crdt_op(path: &std::path::Path, op: &axiom_crdt::TreeOp) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _lock = axiom_ast::IndexLock::acquire(path)?;
    append_record(path, op)?;
    Ok(())
}

/// Every fix recorded in a workspace's patch memory, by fingerprint.
type FixCache = HashMap<String, Vec<axiom_proto::VerifiedFixCandidate>>;

fn load_fix_cache(path: &std::path::Path) -> Result<FixCache> {
    match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw)
            .map_err(|e| anyhow::anyhow!("{path:?} exists but does not parse: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(FixCache::new()),
        Err(e) => Err(anyhow::anyhow!("{path:?} could not be read: {e}")),
    }
}

/// A check that was performed before a provenance record was issued.
#[derive(Debug, Clone)]
pub struct Verification {
    pub passed: bool,
    /// "sandbox" when axiom ran it, "reported" when an agent says it ran
    /// something elsewhere. Never collapse the two: axiom can vouch for the
    /// first and is only repeating the second.
    pub kind: String,
    pub detail: String,
    /// The symbol the check was about, when it named one.
    pub symbol: Option<String>,
    /// What was written above that symbol and its source, when axiom ran the
    /// check on it, so a record issued later can tell whether the code is still
    /// the code that was checked.
    pub source: Option<(String, String)>,
    /// The symbols that one reached when axiom ran the check on it, with the hash of each.
    pub reached: Option<BTreeMap<String, String>>,
    /// When the project's tests started, for the code they were run on.
    pub started: Option<std::time::SystemTime>,
}

/// One outcome of a source write, as `.axiom/source_writes.jsonl` records it:
/// `written`, `merged` (written after merging with changes made since the
/// caller read the symbol) or `conflict` (refused, file untouched).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceWrite {
    /// Seconds since the Unix epoch.
    pub at: u64,
    /// The caller's `agent_identity`, checked where it enters, or `unattributed`.
    pub agent: String,
    pub symbol: String,
    pub outcome: String,
}

/// Every source write recorded so far. A missing log is an empty one.
pub fn load_source_writes(path: &std::path::Path) -> Vec<SourceWrite> {
    read_log(path).unwrap_or_default()
}

/// An in-memory speculative mutation overlay before disk persistence or CRDT commit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StagedMutation {
    pub node_id: String,
    pub symbol_path: String,
    pub content: String,
    /// The symbol as it was before anything was staged on it, or `None` when
    /// staging is what added it.
    pub original: Option<axiom_proto::AstNode>,
    pub timestamp: u64,
}

/// One argument of a declared prompt: name, description, and whether a
/// `prompts/get` without it is refused.
type PromptArgument = (&'static str, &'static str, bool);

/// One entry of `AxiomMcpServer::PROMPTS`: name, description, arguments.
type DeclaredPrompt = (&'static str, &'static str, &'static [PromptArgument]);

pub struct AxiomMcpServer {
    /// Verifications this server knows about, by task id.
    ///
    /// A sandbox run is one kind. It cannot be the only kind: the sandbox
    /// compiles Rust, so requiring one made provenance unreachable for every
    /// Java, Kotlin, Python, TypeScript and Go change, which is most of what the
    /// indexer reads. An agent that ran a project's own suite has verified
    /// something real, and can say so. What it cannot do is pass that off as
    /// axiom's own work, which is why the kind travels with the record.
    pub verifications: Arc<RwLock<HashMap<String, Verification>>>,
    /// In-memory speculative mutation overlay.
    pub staged_mutations: Arc<RwLock<HashMap<String, StagedMutation>>>,
    /// Historical patch memory linking diagnostic fingerprints to verified fixes.
    pub verified_fix_cache: Arc<RwLock<FixCache>>,
    pub ast_index: Arc<AstIndex>,
    pub wasi_engine: Arc<WasiEngine>,
    pub tree_crdt: Arc<TreeCrdt>,
    /// The `.axiom` directory this server reads from and writes to.
    ///
    /// `find_index_file` walks up from the working directory to find the index,
    /// and the server inherits its client's working directory, which may be a
    /// subdirectory of the project. Reads came from the discovered directory
    /// while every write, the ledger, the op log and a persisted mutation, went
    /// to `<cwd>/.axiom`, so an agent working from a subdirectory wrote where
    /// the next read would not look. Recording the directory here and deriving
    /// every path from it keeps the two together.
    axiom_dir: PathBuf,
    /// The op log as this last replayed it, and the lock under which the index
    /// is brought up to date. See `fresh.rs`.
    pub(crate) replayed: std::sync::Mutex<crate::fresh::Replayed>,
    /// The symbols that have left the index while this was running, and when.
    pub(crate) gone: RwLock<HashMap<String, std::time::SystemTime>>,
    /// What agents changed for each other. See `clashes.rs`.
    pub(crate) clashes: std::sync::Mutex<crate::clashes::Clashes>,
    /// The repository this was started in, when nobody has scanned it. It is read
    /// when the first question comes. See `fresh.rs`.
    pub(crate) unscanned: Option<PathBuf>,
    /// The servers for other checkouts of the repository, by the top of each. See
    /// `checkouts.rs`.
    pub(crate) others: std::sync::Mutex<HashMap<PathBuf, Arc<AxiomMcpServer>>>,
}

impl AxiomMcpServer {
    /// The resources the server serves at a fixed URI.
    fn concrete_resources() -> serde_json::Value {
        json!([
            {
                "uri": "axiom://symbols",
                "name": "Axiom Workspace Symbols",
                "description": "All indexed AST symbols in the codebase CAS",
                "mimeType": "application/json"
            },
            {
                "uri": "axiom://ledger",
                "name": "Axiom Attestation Ledger",
                "description": "Cryptographic provenance attestation ledger",
                "mimeType": "application/json"
            },
            {
                "uri": "axiom://fixes",
                "name": "Axiom Verified Fix Cache",
                "description": "Historical AST patch memory linking error signatures to verified mutations",
                "mimeType": "application/json"
            }
        ])
    }

    /// The parameterised resource URIs, read by both `resources/list` and
    /// `resources/templates/list` so the two can never disagree.
    fn resource_templates() -> serde_json::Value {
        json!([
            {
                "uriTemplate": "axiom://symbols/{symbol_path}",
                "name": "AST Symbol",
                "description": "AST metadata, signature, and dependency graph for a symbol",
                "mimeType": "application/json"
            },
            {
                "uriTemplate": "axiom://blast-radius/{symbol_path}",
                "name": "Blast Radius",
                "description": "Pruned test targets and reachability graph for a symbol",
                "mimeType": "application/json"
            },
            {
                "uriTemplate": "axiom://slice/{symbol_path}",
                "name": "Adaptive Context Slice",
                "description": "Token-budgeted context slice (declaration, docstring, callers, callees) for an AST symbol",
                "mimeType": "application/json"
            },
            {
                "uriTemplate": "axiom://fixes/{fingerprint}",
                "name": "Verified Fix Candidate",
                "description": "Historical verified patch candidate matching diagnostic fingerprint",
                "mimeType": "application/json"
            }
        ])
    }

    /// The ledger of issued attestations, under this server's `.axiom`.
    pub fn ledger_path(&self) -> PathBuf {
        self.axiom_dir.join("attestations.json")
    }

    /// The Tree-CRDT operation log, under this server's `.axiom`.
    pub fn op_log_path(&self) -> PathBuf {
        self.axiom_dir.join("crdt_ops.json")
    }

    /// The index this server persists a mutated symbol into.
    pub fn index_path(&self) -> PathBuf {
        self.axiom_dir.join("index.json")
    }

    /// The path to the persisted verified fix cache.
    pub fn fix_cache_path(&self) -> PathBuf {
        self.axiom_dir.join("fix_cache.json")
    }

    /// Where this server's files are.
    pub(crate) fn axiom_dir(&self) -> &std::path::Path {
        &self.axiom_dir
    }

    /// Add a symbol's source, as its file reads now, to a query answer.
    ///
    /// This is the `base_content` a source write needs, so it is cut by the same
    /// `source_extent` the write uses. A symbol that cannot be located gets the
    /// reason instead, which is also why a write would refuse.
    fn attach_source_text(&self, answer: &mut Value, symbol: &str, with_attributes: bool) {
        let source = self.locate_now(symbol).map(|(text, at)| {
            let from = if with_attributes {
                at.leading
            } else {
                at.start
            };
            let lines: Vec<&str> = text.lines().collect();
            lines[from..at.end].join("\n")
        });
        match source {
            Ok(source) => answer["source_text"] = json!(source),
            Err(why) => answer["source_text_unavailable"] = json!(why),
        }
    }

    /// A symbol's file as it reads now, and where the symbol is in it.
    fn locate_now(&self, symbol: &str) -> Result<(String, axiom_ast::SourceExtent), String> {
        let file = self
            .ast_index
            .file_of_symbol(symbol)
            .ok_or_else(|| format!("{symbol} was not indexed from a file"))?;
        let text = std::fs::read_to_string(&file)
            .map_err(|e| format!("could not read {file}: {e}"))?
            .replace("\r\n", "\n");
        let at = self.ast_index.source_extent(symbol, &text)?;
        Ok((text, at))
    }

    /// What is written above a symbol's declaration, and its source. The first
    /// holds its attributes, annotations and decorators, which decide whether
    /// and how the second is compiled.
    fn source_and_what_is_above(&self, symbol: &str) -> Result<(String, String), String> {
        let (text, at) = self.locate_now(symbol)?;
        let lines: Vec<&str> = text.lines().collect();
        // Whatever touches the declaration counts too, read as an attribute or
        // not: an `#if` or a spelling the walk does not know is no less a change.
        let touching = lines[..at.start]
            .iter()
            .rposition(|line| line.trim().is_empty())
            .map_or(0, |blank| blank + 1);
        Ok((
            lines[at.above.min(touching)..at.start].join("\n"),
            lines[at.start..at.end].join("\n"),
        ))
    }

    /// What a check and the record resting on it are compared by: the symbol's
    /// key, or the caller's own words for one the index does not hold.
    fn subject(&self, name: &str) -> Result<String, Unresolved> {
        match self.resolve_symbol(name) {
            Ok(node) => Ok(node.symbol_path),
            Err(Unresolved::Unknown { name, .. }) => Ok(name),
            Err(refused) => Err(refused),
        }
    }

    /// Whether a check still says something about `symbol`, or why it does not.
    fn check_covers(&self, check: &Verification, symbol: &str) -> Result<(), String> {
        if let Some(checked) = &check.symbol
            && checked != symbol
        {
            return Err(format!(
                "the check was about {checked} and the record would be about {symbol}. Run a check of {symbol}, or run the tests without a symbol_path when one run covers several symbols"
            ));
        }
        // By the symbol's own text where the run held on to it, so another
        // agent's edit elsewhere in the file does not matter. Otherwise by the
        // file, which is all there is to go on.
        let changed = match (&check.source, check.started) {
            (Some(then), _) => self.source_and_what_is_above(symbol).as_ref() != Ok(then),
            (None, Some(started)) => match self.ast_index.file_of_symbol(symbol) {
                Some(file) => changed_after(&file, started),
                None => self.gone_since(symbol, started),
            },
            (None, None) => false,
        };
        if changed {
            return Err(format!(
                "{symbol} has changed since the check ran, so the code as it is now has not been checked. Run the check again, with symbol_path set to compare that symbol and not its whole file"
            ));
        }
        Ok(())
    }

    /// What `symbol` reaches, itself not included, with the hash of each.
    fn reached_from(&self, symbol: &str) -> BTreeMap<String, String> {
        let closure = self
            .ast_index
            .forward_closure(symbol, AstIndex::CLOSURE_DEPTH);
        let reached = closure.map(|closure| closure.reachable).unwrap_or_default();
        let others = reached.into_iter().filter(|key| key != symbol);
        others
            .filter_map(|key| {
                let hash = self.ast_index.get_symbol(&key)?.hash;
                Some((key, hash))
            })
            .collect()
    }

    /// What the tests also ran and is not as it was then, as the end of the line that a record
    /// has about its check. Not a refusal: with others at work there is always something, and
    /// nobody could issue a record. By symbol where the run named one, else by file.
    fn changed_below(&self, check: &Verification, symbol: &str) -> String {
        const NAMED: usize = 5;
        let Some(started) = check.started else {
            return String::new();
        };
        let now = self.reached_from(symbol);
        let changed: BTreeSet<String> = match &check.reached {
            Some(then) => {
                let keys = then.keys().chain(now.keys());
                let changed = keys.filter(|key| then.get(*key) != now.get(*key));
                changed.cloned().collect()
            }
            None => {
                // As the index has them, by their path from the root: a record is read on other
                // machines.
                let own = self.ast_index.file_of_key(symbol);
                let changed = now.keys().filter_map(|key| {
                    let changed = changed_after(&self.ast_index.file_of_symbol(key)?, started);
                    let file = self.ast_index.file_of_key(key)?;
                    (changed && Some(&file) != own.as_ref()).then_some(file)
                });
                // What is gone is reached no more, and is still called by its name.
                let nodes = now.keys().map(String::as_str).chain([symbol]);
                let nodes = nodes.filter_map(|key| self.ast_index.get_symbol(key));
                let calls: BTreeSet<String> = nodes
                    .flat_map(|node| node.dependencies)
                    .map(|name| last_name(&name).to_string())
                    .collect();
                let gone = self.all_gone_since(started).into_iter();
                let gone = gone.filter(|key| {
                    calls.contains(last_name(key)) && self.ast_index.get_symbol(key).is_none()
                });
                changed.chain(gone).collect()
            }
        };
        if changed.is_empty() {
            return String::new();
        }
        let named: Vec<&str> = changed.iter().take(NAMED).map(String::as_str).collect();
        let more = match changed.len() - named.len() {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        let named = on_one_line(&named.join(", "));
        format!("; what the symbol uses has changed since: {named}{more}")
    }

    /// Catch up with what other agents recorded, so the next operation's Lamport
    /// stamp is later than theirs and last-writer-wins agrees with the order the
    /// changes were made in.
    pub(crate) fn replay_op_log(&self) -> Result<()> {
        for op in load_crdt_ops(&self.op_log_path())? {
            self.tree_crdt.apply_op(op);
        }
        Ok(())
    }

    /// Record a change to one symbol in the op log and the index, leaving its
    /// file alone. `status` is what to answer once both have been written.
    fn record_mutation(&self, symbol: &str, node_id: &str, content: &str, status: &str) -> Value {
        if let Err(e) = self.replay_op_log() {
            return json!({ "error": format!("nothing was changed: {e}") });
        }
        let kind = self
            .ast_index
            .get_symbol(symbol)
            .map_or_else(|| "function".to_string(), |node| node.kind);
        let op = self
            .tree_crdt
            .insert_node("root", node_id, symbol, &kind, content);
        if let Err(e) = append_crdt_op(&self.op_log_path(), &op) {
            return json!({ "error": format!("could not record the mutation: {e}") });
        }
        self.ast_index.record_content(symbol, content);

        let mut answer = json!({
            "status": status,
            "symbol_path": symbol,
            "crdt_op": op,
            "new_merkle_root": self.tree_crdt.compute_tree_merkle_root(),
            "active_ast_nodes": self.tree_crdt.active_nodes_count()
        });
        // Just this symbol. Writing the whole in-memory index here would also
        // write back every other symbol as this process last saw it, discarding
        // what another agent recorded meanwhile.
        if let Err(e) = self.ast_index.persist_symbol(&self.index_path(), symbol) {
            answer["status"] = json!("INDEX_NOT_SAVED");
            answer["error"] = json!(format!(
                "the change to {symbol} is in the op log and in this server's memory, and could not be saved to the index, so other servers will not see it: {e}"
            ));
        }
        answer
    }

    /// Drop what is staged on a symbol once the op log holds a change to it.
    ///
    /// That is what other agents replay, so from there on a change cannot be
    /// rolled back, whether or not the index could be saved after it. Before
    /// there, nothing happened, and what was staged can be committed again.
    fn unstage_if_recorded(&self, symbol: &str, answer: &Value) {
        if answer.get("crdt_op").is_some() {
            self.staged_mutations.write().unwrap().remove(symbol);
        }
    }

    /// Record an attested mutation as a verified fix candidate in patch memory.
    pub fn record_verified_fix(&self, mut fix: axiom_proto::VerifiedFixCandidate) -> Result<()> {
        if fix.fingerprint.is_empty() {
            fix.fingerprint = axiom_proto::compute_diagnostic_fingerprint(
                if !fix.parent_ast_hash.is_empty() {
                    &fix.parent_ast_hash
                } else {
                    &fix.commit_ast_hash
                },
                &fix.error_signature,
            );
        }
        if fix.timestamp.is_empty() {
            fix.timestamp = chrono::Utc::now().to_rfc3339();
        }
        // Read, add and write under one lock. Each server used to write the
        // whole file from its own memory, which erased what others had added.
        let path = self.fix_cache_path();
        let _lock = axiom_ast::IndexLock::acquire(&path)?;
        let mut fixes = load_fix_cache(&path)?;
        fixes.entry(fix.fingerprint.clone()).or_default().push(fix);
        axiom_ast::write_atomically(&path, serde_json::to_string_pretty(&fixes)?.as_bytes())?;
        *self.verified_fix_cache.write().unwrap() = fixes;
        Ok(())
    }

    /// Find matching verified fixes from patch memory.
    pub fn find_matching_fixes(
        &self,
        symbol_ast_hash: &str,
        error_sig: &str,
    ) -> Vec<axiom_proto::VerifiedFixCandidate> {
        let cache = self.verified_fix_cache.read().unwrap();
        let mut results = Vec::new();
        let target_fp = axiom_proto::compute_diagnostic_fingerprint(symbol_ast_hash, error_sig);
        if let Some(list) = cache.get(&target_fp) {
            results.extend(list.clone());
        }
        if results.is_empty() {
            for list in cache.values() {
                for candidate in list {
                    if candidate.error_signature == error_sig
                        || error_sig.contains(&candidate.error_signature)
                    {
                        results.push(candidate.clone());
                    }
                }
            }
        }
        results
    }
}

fn find_index_file(here: &std::path::Path) -> Option<std::path::PathBuf> {
    let index = |dir: &std::path::Path| dir.join(".axiom").join("index.json");
    let workspace = workspace_around(here, |dir| index(dir).exists())?;
    Some(index(&workspace))
}

/// The top of the repository that `dir` is in, which is what to read when nobody has scanned
/// anything above it.
///
/// Nothing is read outside of a repository. A client can start its servers in the home
/// directory or at the root of a disk, and there is no telling how much is below that. The
/// same goes for a repository with the home directory in it, or that is one, for the settings
/// there. Where that is not known nothing is read.
pub(crate) fn repository_around(dir: &std::path::Path) -> Option<PathBuf> {
    let top = dir.ancestors().find(|dir| dir.join(".git").exists())?;
    // Either can be named through a link, or in capitals on Windows.
    let home = std::env::home_dir()?.canonicalize().ok()?;
    let is_apart = !home.starts_with(top.canonicalize().ok()?);
    is_apart.then(|| top.to_path_buf())
}

impl AxiomMcpServer {
    /// Build a server over whichever index is above the working directory, or over the
    /// repository around it when there is none.
    pub fn new() -> Result<Self> {
        let here = std::env::current_dir().unwrap_or_default();
        match Self::around(&here)? {
            Some(server) => Ok(server),
            None => Self::with_index(None),
        }
    }

    /// The same for the index or the repository around `here`, or nothing without either.
    pub(crate) fn around(here: &std::path::Path) -> Result<Option<Self>> {
        if let Some(index) = find_index_file(here) {
            return Self::with_index(Some(&index)).map(Some);
        }
        let Some(repository) = repository_around(here) else {
            return Ok(None);
        };
        // At its top, so that what is written is found from every directory in it.
        let mut server = Self::with_index(Some(&repository.join(".axiom/index.json")))?;
        server.unscanned = Some(repository);
        Ok(Some(server))
    }

    /// Build a server over an explicit index, or over an empty one when given
    /// `None`.
    ///
    /// `new` searches upwards from the working directory, which is right for a
    /// server an agent starts inside a project and wrong for anything that must
    /// not depend on what happens to be above it. A test that constructs a
    /// server through `new` is really testing this machine's directory tree.
    pub fn with_index(index_path: Option<&std::path::Path>) -> Result<Self> {
        // Reads and writes share one directory. When an index was discovered,
        // it is that index's own `.axiom`; otherwise it is `<cwd>/.axiom`, so a
        // server started with no index still writes somewhere consistent.
        let axiom_dir = match index_path.and_then(|p| p.parent()) {
            Some(dir) => dir.to_path_buf(),
            None => std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(".axiom"),
        };

        let wasi_engine = Arc::new(WasiEngine::new()?);
        // Each server is a distinct replica. Sharing one id across processes
        // makes concurrent agents produce identical Lamport stamps, and a
        // last-writer-wins rule cannot order a tie it cannot see.
        let tree_crdt = Arc::new(TreeCrdt::new(std::process::id()));

        // Advisory, so a damaged one is reported and does not stop the server.
        let initial_fixes = load_fix_cache(&axiom_dir.join("fix_cache.json")).unwrap_or_else(|e| {
            eprintln!("Warning: patch memory is unavailable: {e}");
            FixCache::new()
        });

        let server = Self {
            verifications: Arc::new(RwLock::new(HashMap::new())),
            staged_mutations: Arc::new(RwLock::new(HashMap::new())),
            verified_fix_cache: Arc::new(RwLock::new(initial_fixes)),
            ast_index: Arc::new(AstIndex::new()),
            wasi_engine,
            tree_crdt,
            axiom_dir,
            replayed: Default::default(),
            gone: Default::default(),
            clashes: Default::default(),
            unscanned: None,
            others: Default::default(),
        };
        if index_path.is_none() {
            // One that is there was not asked for. One written later is.
            server.ast_index.disregard(&server.index_path());
        }
        // What cannot be read is refused by every request until it can be, and
        // not here, since `axiom scan` builds a server too and is the repair.
        let _ = server.read_workspace();
        Ok(server)
    }

    /// Look for the toolchains of the languages in the index, so that the first
    /// evaluation does not have to.
    ///
    /// On a thread of its own, and only for a server that will be there for that
    /// evaluation. This used to be a part of building one, so every command and
    /// the first answer of every session waited for each compiler in turn to
    /// print its version: 7 to 16 s of a start that otherwise took 2.5, on a
    /// tree of Java, Kotlin and Scala.
    pub fn warm_up(&self) {
        let languages = self.ast_index.detected_languages();
        std::thread::spawn(move || {
            let languages: Vec<&str> = languages.iter().map(String::as_str).collect();
            axiom_vmm::daemon::DaemonPool::global().warmup(&languages);
        });
    }

    /// Populate the workspace with the demo symbols the walkthrough uses.
    ///
    /// This used to run inside `new` whenever the index was empty, which made a
    /// workspace nobody had scanned answer confidently about
    /// `auth::service::validate_token` and hand back a blast radius for it. That
    /// symbol is in no real codebase, and an agent following the usage guide,
    /// which uses exactly that name, had no way to tell it was talking to a
    /// fixture. Seeding is now something `axiom demo` asks for.
    /// The empty-index guard this used to carry belonged to the version that ran
    /// automatically. A caller that asks for the demo data means it whatever the
    /// workspace already holds, and keeping the guard made the call quietly do
    /// nothing wherever an index existed, so `axiom demo` then queried a symbol
    /// it had not inserted and reported zeros.
    pub fn seed_demo_workspace(&self) {
        {
            self.ast_index.index_node(
                "auth::service::validate_token",
                "function",
                "pub fn validate_token(t: &str) -> bool { t.len() > 10 }",
                vec!["jwt::verifier".into()],
            );
            self.ast_index.index_node(
                "auth::service::login",
                "function",
                "pub fn login(user: &str, pass: &str) -> bool { true }",
                vec!["auth::service::validate_token".into()],
            );
            self.ast_index.index_node(
                "auth::test::test_validate_token",
                "test",
                "pub fn test_validate_token() { assert!(validate_token(\"valid_token_123\")); }",
                vec!["auth::service::validate_token".into()],
            );
            self.ast_index.index_node(
                "auth::test::test_login_flow",
                "test",
                "pub fn test_login_flow() { assert!(login(\"admin\", \"pass\")); }",
                vec!["auth::service::login".into()],
            );
        }
    }

    /// The answer to a ping, which needs nothing from the server but its being there.
    pub fn pong(id: Value) -> JsonRpcResponse {
        JsonRpcResponse {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(json!({})),
            error: None,
        }
    }

    pub async fn handle_request(&self, req: JsonRpcRequest) -> JsonRpcResponse {
        let id = req.id.unwrap_or(Value::Null);
        match req.method.as_str() {
            "initialize" => JsonRpcResponse {
                jsonrpc: "2.0".to_string(),
                id,
                result: Some(json!({
                    "protocolVersion": "2024-11-05",
                    "serverInfo": {
                        "name": "axiom",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "capabilities": {
                        "tools": {},
                        "resources": { "subscribe": false, "listChanged": false },
                        "prompts": { "listChanged": false }
                    },
                    // The loop these tools are for, in the field MCP provides so
                    // a client can put it in front of the model without the
                    // agent having to discover the order by trial.
                    "instructions": format!(
                        "{INSTRUCTIONS}\n\nThis server was started in {}. When you work in another git worktree of that repository, send your directory as workspace with each call.",
                        self.workspace().to_string_lossy().replace('\\', "/")
                    )
                })),
                error: None,
            },

            "ping" => Self::pong(id),

            "resources/list" => JsonRpcResponse {
                jsonrpc: "2.0".to_string(),
                id,
                result: Some(json!({
                    "resources": Self::concrete_resources(),
                    "resourceTemplates": Self::resource_templates()
                })),
                error: None,
            },

            // A conformant client discovers URI templates here, not in
            // `resources/list`. Answering "method not found" left the four
            // templates the server serves undiscoverable by anything that
            // follows the spec, and turned a routine capability probe into an
            // error the client had to explain away. Both arms read one list, so
            // a template added to `resource_templates` appears in both without
            // anyone remembering to copy it.
            "resources/templates/list" => JsonRpcResponse {
                jsonrpc: "2.0".to_string(),
                id,
                result: Some(json!({ "resourceTemplates": Self::resource_templates() })),
                error: None,
            },

            "resources/read" => {
                let uri = req
                    .params
                    .as_ref()
                    .and_then(|p| p.get("uri"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");

                match self.handle_resource_read(uri) {
                    Ok(val) => JsonRpcResponse {
                        jsonrpc: "2.0".to_string(),
                        id,
                        result: Some(json!({
                            "contents": [
                                {
                                    "uri": uri,
                                    "mimeType": "application/json",
                                    "text": serde_json::to_string_pretty(&val).unwrap_or_default()
                                }
                            ]
                        })),
                        error: None,
                    },
                    Err(e) => JsonRpcResponse {
                        jsonrpc: "2.0".to_string(),
                        id,
                        result: None,
                        error: Some(json!({
                            "code": -32602,
                            "message": e
                        })),
                    },
                }
            }

            "prompts/list" => JsonRpcResponse {
                jsonrpc: "2.0".to_string(),
                id,
                result: Some(self.with_workspace(json!({ "prompts": Self::declared_prompts() }))),
                error: None,
            },

            "prompts/get" => {
                let name = req
                    .params
                    .as_ref()
                    .and_then(|p| p.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let args = req
                    .params
                    .as_ref()
                    .and_then(|p| p.get("arguments"))
                    .cloned()
                    .unwrap_or(json!({}));

                match self.handle_prompt_get(name, &args) {
                    Ok(val) => JsonRpcResponse {
                        jsonrpc: "2.0".to_string(),
                        id,
                        result: Some(val),
                        error: None,
                    },
                    Err(e) => JsonRpcResponse {
                        jsonrpc: "2.0".to_string(),
                        id,
                        result: None,
                        error: Some(json!({
                            "code": -32602,
                            "message": e
                        })),
                    },
                }
            }

            "tools/list" => JsonRpcResponse {
                jsonrpc: "2.0".to_string(),
                id,
                result: Some(self.with_workspace(json!({
                    "tools": [
                        {
                            "name": "axiom_query_symbol",
                            "description": "Look up one indexed symbol. A shorter name resolves when it identifies exactly one symbol; a name matching several returns the candidates instead of choosing. Provide token_budget for an adaptive context slice (decl, docstring, callers, callees).",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "symbol_path": { "type": "string", "description": "Symbol path e.g. auth::service::validate_token" },
                                    "token_budget": { "type": "integer", "description": "Optional token budget for adaptive context slicing (default 500)" },
                                    "with_attributes": { "type": "boolean", "description": "If true, source_text starts at the attributes, decorators and doc comment above the declaration, not at the declaration" }
                                },
                                "required": ["symbol_path"]
                            }
                        },
                        {
                            "name": "axiom_get_blast_radius",
                            "description": "The tests that reach a symbol, so a change can be checked without running everything. impacted_tests holds what to run: direct dependents, and tests reaching the symbol through an accessor. tests_by_depth also lists tests that reach it through another class, at depth 2 and beyond, which are not in impacted_tests because including them costs more precision than it gains; widen max_depth to move them into the answer. causal_paths provides the propagation path from target symbol to each test. An empty result means none were found in the index, which is not the same as nothing being affected. It is what to run first after one edit, not proof that nothing else breaks: ask axiom_affected_tests before the change is finished.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "symbol_path": { "type": "string" },
                                    "max_depth": { "type": "integer", "default": 1, "description": "Graph traversal depth (default 1 for targeted direct dependents)" }
                                },
                                "required": ["symbol_path"]
                            }
                        },
                        {
                            "name": "axiom_affected_tests",
                            "description": "Every test that a change can make fail, so that the others can be left out. The change is all that is different between a git revision and the files as they are now, committed or not, untracked files included. Each changed line is charged to its symbol, or to everything in its file when it is in none, and those are followed as far as they go, in the code from before as well for what was removed. commands runs the tests: use those as they are, with axiom_run_tests. Where shown_in_part counts more of them than there are here, `axiom affected --format commands` prints all. When run_everything is true, run_everything_because says what could not be followed, such as a manifest, a data file nothing names or a language that is not read, and commands runs the whole suite. changed_and_untested lists changed symbols that no test leads to, which a green run says nothing about. recording is there when `axiom record` kept what each test of a Java project ran, and says how many tests that left out and added, or why it was not used. It follows the code as written: a test that gets to it by a name put together at run time, a network or a database is not seen.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "since": { "type": "string", "default": "HEAD", "description": "The git revision to compare with: HEAD for what is not committed yet, main or origin/main for a branch. A branch is compared with the commit where it left that revision" }
                                }
                            }
                        },
                        {
                            "name": "axiom_eval_patch",
                            "description": "Run a snippet and report what happened. The snippet is written in the language of the file the symbol came from, and is run by that language's toolchain: rustc for Rust, wasmtime for a WAT or wasm snippet, and python, node, deno or tsc, go and javac for the rest. A symbol the index does not recognise is treated as Rust, and 'anonymous' forces it; pass a symbol that is indexed to have its own language chosen. Takes a few hundred milliseconds, since it invokes a real compiler. engine says which one answered. The snippet runs with a confined environment, so it cannot read the signing key or the operator's other secrets. A language with no evaluator, a toolchain that is not installed, and a name matching several symbols are all refused rather than guessed at, and a snippet that does not terminate is killed, along with anything it started, and reported as TIMEOUT. Never returns PASSED for something that did not run.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "symbol_path": { "type": "string", "description": "The symbol whose language to evaluate in; an unrecognised name is treated as Rust, 'anonymous' forces Rust" },
                                    "code_snippet": { "type": "string", "description": "The code to run. Rust and WAT run in tier 1; other languages in their own toolchain" }
                                },
                                "required": ["code_snippet"]
                            }
                        },
                        {
                            "name": "axiom_attest_commit",
                            "description": "Record that a change to a symbol was checked, tying the prompt, the symbol and the check together. Only issued against a check that happened and passed, and that was about this symbol when it named one. Signed when a signing key is configured.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "prompt": { "type": "string" },
                                    "symbol_path": { "type": "string" },
                                    "ctop_task_id": { "type": "string" },
                                    "agent_identity": { "type": "string", "description": "What to record as the author. Self-declared: axiom stores what you send and does not check it. It is covered by the seal, so it cannot be edited afterwards, and by the signature when a key is configured, which is what ties it to an issuer. Omit it and the record reads 'unattributed' rather than naming an agent nothing established. Printable single-line text, at most 128 characters." },
                                    "error_signature": { "type": "string", "description": "Optional error signature this attested mutation resolves, recording it into patch memory" },
                                    "patch_content": { "type": "string", "description": "Optional code patch content associated with the verified fix" }
                                },
                                "required": ["prompt", "symbol_path", "ctop_task_id"]
                            }
                        },
                        {
                            "name": "axiom_apply_mutation",
                            "description": "Apply a Tree-CRDT mutation to one symbol and persist it, or stage/commit/rollback speculative in-memory mutations. Only that symbol is written, so a concurrent agent sharing the workspace does not lose its work. With write_source, the symbol's source file is changed too, and edit says how: replace writes the symbol's new text, merged with whatever other agents changed in it since you read it; insert_after adds a new symbol below it; delete takes it out. Two changes to the same lines are refused as CONFLICT, and so are two that do not fit together, as when one renames a variable that the other uses, and text that would change what the rest of the file declares, with the file untouched. used_elsewhere in the answer names the code that uses a declaration you changed or deleted: it is not changed with it. merged_content is the symbol as it reads now when somebody else had changed it.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "node_id": { "type": "string", "description": "Tree-CRDT node identifier" },
                                    "symbol_path": { "type": "string", "description": "Symbol path being modified" },
                                    "content": { "type": "string", "description": "New source content of the symbol. With edit insert_after: the text to add, indented as it should be in the file." },
                                    "write_source": { "type": "boolean", "description": "If true, make the change in the symbol's source file, as edit says." },
                                    "edit": { "type": "string", "enum": SourceEdit::KINDS, "default": SourceEdit::KINDS[0], "description": "With write_source. replace: content is the symbol's new text, from its declaration line to the end of its body, and is merged with changes made there since base_content was read. insert_after: content is added below the symbol, which stays as it is; no base_content. delete: the symbol goes, with its attributes and doc comment; base_content is what you read with with_attributes set, and no content." },
                                    "with_attributes": { "type": "boolean", "description": "With write_source and edit replace: base_content and content start at the attributes, decorators and doc comment above the declaration, as axiom_query_symbol returns them when with_attributes is set there too." },
                                    "base_content": { "type": "string", "description": "With write_source: the symbol's text as you read it, the source_text returned by axiom_query_symbol. On CONFLICT, resend with the current_content the refusal returned." },
                                    "agent_identity": { "type": "string", "description": "With write_source: who is writing, recorded in .axiom/source_writes.jsonl beside the outcome so axiom dashboard can show which agents collided. Agents that share one server are told what the others changed only if each gives its own. Omit to be recorded as unattributed." },
                                    "speculative": { "type": "boolean", "description": "If true, stage mutation in memory without persisting to disk or CRDT log" },
                                    "commit_staged": { "type": "boolean", "description": "If true, commit a previously staged speculative mutation" },
                                    "rollback_staged": { "type": "boolean", "description": "If true, discard a staged speculative mutation and restore previous AST state" }
                                },
                                "required": ["symbol_path"]
                            }
                        },
                        {
                            "name": "axiom_record_verification",
                            "description": "Record the outcome of a check run outside the sandbox, such as a project's own test suite, so a provenance record can rest on it. Axiom stores what you report and marks it as reported rather than as its own work. A task_id axiom ran itself is refused.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "task_id": { "type": "string", "description": "Identifier to attest against later" },
                                    "passed": { "type": "boolean", "description": "Whether the check succeeded" },
                                    "command": { "type": "string", "description": "What was run, recorded verbatim in the provenance record" }
                                },
                                "required": ["task_id", "passed", "command"]
                            }
                        },
                        {
                            "name": "axiom_search_regex",
                            "description": "Search the text of the files in the repository, whatever language or format they are in, falling back to symbol names. It goes line by line. Literal by default; set mode=regex for a pattern. more_matches says that there are more than max_results. What was left out is named, so look there with another tool before you take the matches for all there are: directories_not_searched has the names of hidden directories such as .claude, of dependencies and of build output, withheld_files the files with a secret in them, and too_large those of more than 8 MB. An answer without a match says in not_searched what else is left out, such as what .gitignore names. line_content is cut around the match when a line is long.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "query": { "type": "string", "description": "Text to find, or a regular expression when mode is regex" },
                                    "mode": {
                                        "type": "string",
                                        "enum": ["literal", "regex", "auto"],
                                        "default": "literal",
                                        "description": "How to read the query. literal (default) treats it as plain text, so characters like . ( ) < > match themselves. regex compiles it as a pattern. auto uses regex only when the query contains a construct that is meaningless as literal text. The mode actually applied comes back in the response."
                                    },
                                    "max_results": { "type": "integer", "default": 20 }
                                },
                                "required": ["query"]
                            }
                        },
                        {
                            "name": "axiom_quick_tests",
                            "description": "Run tests of a Java project (Maven, JUnit 4 or 5) without its build, for a first answer while you work. Use it after an edit, where you would run mvn test for a few classes: only the source that changed and what uses a changed declaration is compiled, apart from target, and the tests run as the build ran them. That is seconds where Maven compiles a whole module. The first call runs the build, to learn from it, and so does each one where this cannot know the answer, such as after a change to a pom.xml; why_the_build says so. signal is RED for a failing test or source that does not compile, with failures or does_not_compile; GREEN_SO_FAR when every test that was asked for ran and passed; NOT_ESTABLISHED otherwise, with not_run. not_checked names what the build refuses beside errors, such as Error Prone, and was not looked at. Nothing is recorded and there is no verdict to attest: run confirm_with by axiom_run_tests for that.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "tests": { "type": "array", "items": { "type": "string" }, "description": "Test classes as Maven takes them: GateTest, shop.GateTest, Gate*, GateTest#opens. Omit it for those that the change since a revision can make fail, the nearest 50 where there are more" },
                                    "since": { "type": "string", "default": "HEAD", "description": "Without tests: the git revision to compare with" },
                                    "test_command": { "type": "string", "description": "The command for when the build is needed, in place of mvn test for these classes. It is started at the root of the repository" }
                                }
                            }
                        },
                        {
                            "name": "axiom_run_tests",
                            "description": "Run the project's own test command and record the outcome so a provenance record can rest on it. Unlike axiom_record_verification, axiom runs the command itself and observes the exit code, so the record says 'executed', not 'reported'. Take the command from axiom_affected_tests, or build it from the tests axiom_get_blast_radius named, so only the affected tests run: for example 'cargo test --test e2e_test search_modes', or 'pytest tests/test_gate.py::test_is_open'. The command runs in the workspace root with a confined environment, so it cannot read the signing key, and is killed with everything it started if it outruns AXIOM_TEST_TIMEOUT_SECS (default 600). A non-zero exit is recorded as a failed check; attesting against a failed check is refused. tests_executed is the number of tests the output says ran, or null when it gives none; a command that succeeds having run zero answers NO_TESTS_RAN and records nothing.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "command": { "type": "string", "description": "The test command to run, e.g. 'cargo test --test e2e_test name' or 'pytest file::test'" },
                                    "task_id": { "type": "string", "description": "Identifier to attest against later; one is generated if omitted" },
                                    "symbol_path": { "type": "string", "description": "The symbol the tests are about. The check can then only be attested for that symbol, and only while its source is what it was when the tests ran. Omit it when one run covers several symbols; the record then says that none was named" }
                                },
                                "required": ["command"]
                            }
                        }
                    ]
                }))),
                error: None,
            },

            "tools/call" => {
                let params = req.params.unwrap_or(json!({}));
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));

                match self.execute_tool(name, args).await {
                    Ok(val) => {
                        // A tool that ran and reported a problem carries an
                        // `error` field in its payload. MCP surfaces such a
                        // result to the model only when `isError` is set, so a
                        // not-found or refusal reaches the agent as something to
                        // react to rather than as an ordinary answer. It stays a
                        // result, not a JSON-RPC error, because the tool did run.
                        let is_error = val.get("error").is_some();
                        JsonRpcResponse {
                            jsonrpc: "2.0".to_string(),
                            id,
                            result: Some(json!({
                                "content": [{
                                    "type": "text",
                                    "text": serde_json::to_string_pretty(&val).unwrap_or_default()
                                }],
                                "isError": is_error
                            })),
                            error: None,
                        }
                    }
                    Err(e) => JsonRpcResponse {
                        jsonrpc: "2.0".to_string(),
                        id,
                        result: Some(json!({
                            "content": [{
                                "type": "text",
                                "text": format!("Error: {}", e)
                            }],
                            "isError": true
                        })),
                        error: None,
                    },
                }
            }

            _ => JsonRpcResponse {
                jsonrpc: "2.0".to_string(),
                id,
                result: None,
                error: Some(json!({
                    "code": -32601,
                    "message": format!("Method '{}' not found", req.method)
                })),
            },
        }
    }

    fn handle_resource_read(&self, uri: &str) -> Result<Value, String> {
        let stale = self.catch_up()?;
        let mut answer = self.resource(uri)?;
        // It has no arguments to name a checkout in, so it says which one it is about.
        let place = self.place_of(uri, &Value::Null);
        let named = place.ok().and_then(|place| place.named);
        if let Some(answer) = answer.as_object_mut() {
            answer.extend(stale.map(|stale| ("index_stale".to_string(), stale)));
            answer.extend(named.map(|named| ("workspace".to_string(), json!(named))));
        }
        Ok(answer)
    }

    fn resource(&self, uri: &str) -> Result<Value, String> {
        if uri == "axiom://symbols" {
            let symbols = self.ast_index.symbol_paths();
            return Ok(json!({
                "total": symbols.len(),
                "symbols": symbols
            }));
        }

        if let Some(name) = uri.strip_prefix("axiom://symbols/") {
            let node = self.resolve_symbol(name).map_err(|e| e.to_string())?;
            return Ok(json!(node));
        }

        if uri == "axiom://ledger" {
            let ledger_path = self.ledger_path();
            let records = load_attestations_from(&ledger_path).map_err(|e| e.to_string())?;
            return Ok(json!({
                "count": records.len(),
                "attestations": records
            }));
        }

        if let Some(seal) = uri.strip_prefix("axiom://ledger/") {
            let ledger_path = self.ledger_path();
            let records = load_attestations_from(&ledger_path).map_err(|e| e.to_string())?;
            if let Some(record) = records.iter().find(|r| r.seal == seal) {
                return Ok(json!(record));
            }
            return Err(format!("Seal '{seal}' not found in attestation ledger"));
        }

        if let Some(symbol_query) = uri.strip_prefix("axiom://blast-radius/") {
            let (symbol, query) = symbol_query.split_once('?').unwrap_or((symbol_query, ""));
            let depth = query
                .split('&')
                .find_map(|p| p.strip_prefix("depth="))
                .and_then(|d| d.parse::<usize>().ok())
                .unwrap_or(1);
            let node = self.resolve_symbol(symbol).map_err(|e| e.to_string())?;
            return self
                .ast_index
                .compute_blast_radius(&node.symbol_path, depth)
                .map(|radius| json!(radius))
                .ok_or_else(|| format!("Blast radius could not be computed for '{symbol}'"));
        }

        if let Some(symbol_query) = uri.strip_prefix("axiom://slice/") {
            let (symbol, query) = symbol_query.split_once('?').unwrap_or((symbol_query, ""));
            let budget = query
                .split('&')
                .find_map(|p| p.strip_prefix("budget="))
                .and_then(|b| b.parse::<usize>().ok());
            let node = self.resolve_symbol(symbol).map_err(|e| e.to_string())?;
            return self
                .ast_index
                .get_symbol_slice(&node.symbol_path, budget)
                .map(|slice| json!(slice))
                .ok_or_else(|| format!("Context slice could not be computed for '{symbol}'"));
        }

        if uri == "axiom://fixes" {
            let cache = self.verified_fix_cache.read().unwrap();
            let count: usize = cache.values().map(|v| v.len()).sum();
            return Ok(json!({
                "count": count,
                "fixes": *cache
            }));
        }

        if let Some(fp) = uri.strip_prefix("axiom://fixes/") {
            let cache = self.verified_fix_cache.read().unwrap();
            if let Some(candidates) = cache.get(fp) {
                return Ok(json!({
                    "fingerprint": fp,
                    "candidates": candidates
                }));
            }
            return Err(format!(
                "Fingerprint '{fp}' not found in verified fix cache"
            ));
        }

        Err(format!("Resource URI '{uri}' is not supported"))
    }

    /// Every prompt this server advertises, with its arguments.
    ///
    /// `prompts/list` renders this and `prompts/get` validates against it, so the
    /// declaration and the dispatch cannot disagree about a name or about which
    /// arguments are required. They used to be two hand-kept copies, which is the
    /// shape that produced the tool-schema bugs `declared_tools_are_dispatched`
    /// now pins: a schema is all an agent has to go on, and a mismatch is answered
    /// with a complaint about a name the agent was never shown.
    const PROMPTS: &[DeclaredPrompt] = &[
        (
            "axiom_review_patch",
            "Review a proposed code patch against AST blast radius and security rules",
            &[("symbol_path", "Symbol path being reviewed", true)],
        ),
        (
            "axiom_targeted_refactor",
            "Safely refactor a code symbol using blast radius test selection and atomic mutations",
            &[
                ("target_symbol", "The symbol to refactor", true),
                ("goal", "Refactoring objective", true),
            ],
        ),
        (
            "axiom_attest_task",
            "Attest a task completion with cryptographic Merkle proof",
            &[
                ("prompt", "The user task prompt", true),
                ("symbol_path", "The modified symbol", true),
                ("ctop_task_id", "CTOP task ID", false),
            ],
        ),
    ];

    /// `PROMPTS` as the JSON `prompts/list` returns.
    fn declared_prompts() -> Value {
        Value::Array(
            Self::PROMPTS
                .iter()
                .map(|(name, description, arguments)| {
                    json!({
                        "name": name,
                        "description": description,
                        "arguments": arguments
                            .iter()
                            .map(|(arg, arg_description, required)| json!({
                                "name": arg,
                                "description": arg_description,
                                "required": required,
                            }))
                            .collect::<Vec<_>>(),
                    })
                })
                .collect(),
        )
    }

    /// Refuse a `prompts/get` that omits an argument the declaration marks required.
    ///
    /// Each handler below reads its arguments with a default of the empty string,
    /// which without this check renders a missing required argument into the
    /// prompt text: an agent is handed an instruction to refactor a symbol with no
    /// name, or to review a patch to nothing, and cannot tell that from a real
    /// request. It is the same defect as a tool schema that advertises an argument
    /// the dispatch does not read, and it belongs to the same rule: never answer
    /// with something the caller has no way to know is wrong.
    fn check_required_prompt_arguments(name: &str, args: &Value) -> Result<(), String> {
        let (_, _, arguments) = Self::PROMPTS
            .iter()
            .find(|(prompt, _, _)| *prompt == name)
            .ok_or_else(|| format!("Unknown prompt: {name}"))?;

        let missing: Vec<&str> = arguments
            .iter()
            .filter(|(_, _, required)| *required)
            .map(|(arg, _, _)| *arg)
            .filter(|arg| {
                args.get(arg)
                    .and_then(|v| v.as_str())
                    .is_none_or(|v| v.trim().is_empty())
            })
            .collect();

        if missing.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Prompt '{name}' requires {missing:?}; without them the rendered prompt \
                 would name no symbol at all"
            ))
        }
    }

    /// The symbol a prompt is about. One the index does not hold is passed
    /// through, since a prompt may be about code not written yet; a name that
    /// means several symbols, or a stale reference, is refused, because the
    /// prompt would otherwise be rendered about whichever the reader assumes.
    fn symbol_for_prompt(&self, name: &str) -> Result<String, String> {
        match self.resolve_symbol(name) {
            Ok(node) => Ok(node.symbol_path),
            Err(Unresolved::Unknown { name, .. }) => Ok(name),
            Err(refused) => Err(refused.to_string()),
        }
    }

    fn handle_prompt_get(&self, name: &str, args: &Value) -> Result<Value, String> {
        let place = self.place_of(name, args);
        let place = place.map_err(|refused| match &refused["error"] {
            Value::String(why) => why.clone(),
            _ => refused.to_string(),
        })?;
        let server = place.server.as_deref().unwrap_or(self);
        let stale = server.catch_up()?;
        let mut prompt = server.prompt(name, args)?;
        if let Some(Value::String(text)) = prompt.pointer_mut("/messages/0/content/text") {
            if let Some(named) = place.named {
                text.push_str(&format!(
                    "\n\n### Checkout:\n{named}\nSend it as workspace with each call."
                ));
            }
            if let Some(stale) = stale {
                text.push_str(&format!("\n\n### Index is stale:\n{stale}"));
            }
        }
        Ok(prompt)
    }

    fn prompt(&self, name: &str, args: &Value) -> Result<Value, String> {
        Self::check_required_prompt_arguments(name, args)?;

        match name {
            "axiom_review_patch" => {
                let symbol_path = args
                    .get("symbol_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let resolved_sym = self.symbol_for_prompt(symbol_path)?;
                let mut prompt_text = format!(
                    "ACTION: REVIEW_PATCH | SYM: {} | VERIFY: AST_SIG,BLAST_RADIUS,SANDBOX",
                    resolved_sym
                );
                if let Some(slice) = self.ast_index.get_symbol_slice(&resolved_sym, Some(600)) {
                    let br = self.ast_index.compute_blast_radius(&resolved_sym, 2);
                    let impacted_tests = br
                        .as_ref()
                        .map(|b| b.impacted_tests.clone())
                        .unwrap_or_default();
                    let causal_lines: Vec<String> = br
                        .as_ref()
                        .map(|b| {
                            b.causal_paths
                                .iter()
                                .take(5)
                                .map(|(t, p)| format!("- {} -> {}", t, p.join(" -> ")))
                                .collect()
                        })
                        .unwrap_or_default();
                    let causal_summary = if causal_lines.is_empty() {
                        "None detected".to_string()
                    } else {
                        causal_lines.join("\n")
                    };
                    prompt_text.push_str(&format!(
                        "\n\n### Pre-Computed Sub-Graph Context for '{}':\n{}\n\n### Impacted Tests ({}):\n{:?}\n\n### Causal Propagation Paths:\n{}",
                        resolved_sym, slice.rendered_slice, impacted_tests.len(), impacted_tests, causal_summary
                    ));
                }
                Ok(json!({
                    "description": "Review a proposed code patch against AST blast radius and security rules",
                    "messages": [
                        {
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": prompt_text
                            }
                        }
                    ]
                }))
            }

            "axiom_targeted_refactor" => {
                let target_symbol = args
                    .get("target_symbol")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let goal = args.get("goal").and_then(|v| v.as_str()).unwrap_or("");
                let resolved_sym = self.symbol_for_prompt(target_symbol)?;
                let mut prompt_text = format!(
                    "ACTION: TARGETED_REFACTOR | TARGET: {} | GOAL: {}\nSTEPS: axiom_query_symbol -> axiom_get_blast_radius -> axiom_apply_mutation -> axiom_eval_patch/axiom_run_tests -> axiom_attest_commit",
                    resolved_sym, goal
                );
                if let Some(slice) = self.ast_index.get_symbol_slice(&resolved_sym, Some(600)) {
                    let br = self.ast_index.compute_blast_radius(&resolved_sym, 2);
                    let impacted = br
                        .as_ref()
                        .map(|b| b.impacted_tests.clone())
                        .unwrap_or_default();
                    prompt_text.push_str(&format!(
                        "\n\n### Pre-Computed Context for Target '{}':\n{}\n\n### Impacted Test Targets To Keep Green:\n{:?}\n\n### Refactoring Directives:\n- Targeted Symbol: {}\n- Context Budget: ~{} tokens\n- Downstream Impact: {} test suites",
                        resolved_sym, slice.rendered_slice, impacted, resolved_sym, slice.estimated_tokens, impacted.len()
                    ));
                }
                Ok(json!({
                    "description": "Safely refactor a code symbol using blast radius test selection and atomic mutations",
                    "messages": [
                        {
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": prompt_text
                            }
                        }
                    ]
                }))
            }

            "axiom_attest_task" => {
                let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
                let symbol_path = args
                    .get("symbol_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let resolved_sym = self.symbol_for_prompt(symbol_path)?;
                let mut prompt_text = format!(
                    "ACTION: ATTEST_TASK | TASK: {} | SYM: {} | REQ: VERIFICATION_PASSED",
                    prompt, resolved_sym
                );
                if let Some(node) = self.ast_index.get_symbol(&resolved_sym) {
                    let root = self.ast_index.compute_merkle_root();
                    prompt_text.push_str(&format!(
                        "\n\n### Task Attestation Context:\n- Symbol: {} [{}]\n- Current AST Hash: {}\n- Merkle Commit Root: {}\n- Next: Supply passing ctop_task_id from axiom_eval_patch or axiom_run_tests to axiom_attest_commit.",
                        resolved_sym, node.kind, node.hash, root
                    ));
                }
                Ok(json!({
                    "description": "Attest a task completion with cryptographic Merkle proof",
                    "messages": [
                        {
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": prompt_text
                            }
                        }
                    ]
                }))
            }

            _ => Err(format!("Prompt '{}' not found", name)),
        }
    }

    /// Run a tool in the checkout that the call is about.
    async fn execute_tool(&self, tool_name: &str, args: Value) -> Result<Value> {
        let place = match self.place_of(tool_name, &args) {
            Ok(place) => place,
            Err(refused) => return Ok(refused),
        };
        let server = place.server.as_deref().unwrap_or(self);
        let mut answer = server.execute_here(tool_name, args).await?;
        if let (Some(named), Some(answer)) = (place.named, answer.as_object_mut()) {
            answer.insert("workspace".to_string(), json!(named));
        }
        Ok(answer)
    }

    /// Run a tool on an index that is up to date, or with an answer that says how
    /// it is not.
    async fn execute_here(&self, tool_name: &str, args: Value) -> Result<Value> {
        let stale = match self.catch_up() {
            Ok(stale) => stale,
            Err(damaged) => return Ok(json!({ "error": damaged })),
        };
        self.was_asked();
        let asking = args
            .get("agent_identity")
            .is_some_and(|name| !name.is_null());
        let asking = asking.then(|| agent_identity_of(&args).ok()).flatten();
        let mut answer = self.run_tool(tool_name, args).await?;
        if let Some(answer) = answer.as_object_mut() {
            // Afterwards, so that what was written just now is looked at too.
            let others = self.others_changed(asking.as_deref());
            let about = [("index_stale", stale), ("others_changed", others)];
            let about = about
                .into_iter()
                .filter_map(|(name, what)| Some((name.to_string(), what?)));
            answer.extend(about);
        }
        Ok(answer)
    }

    async fn run_tool(&self, tool_name: &str, args: Value) -> Result<Value> {
        match tool_name {
            "axiom_query_symbol" => {
                let raw_symbol = match required_str(&args, "symbol_path") {
                    Ok(s) => s,
                    Err(e) => return Ok(json!({ "error": e })),
                };
                let token_budget = match args.get("token_budget") {
                    None | Some(Value::Null) => None,
                    _ => match optional_count(&args, "token_budget", 0) {
                        Ok(n) => Some(n),
                        Err(e) => return Ok(json!({ "error": e })),
                    },
                };

                let with_attributes = match optional_flag(&args, "with_attributes", false) {
                    Ok(with) => with,
                    Err(e) => return Ok(json!({ "error": e })),
                };

                let node = match self.resolve_symbol(raw_symbol) {
                    Ok(node) => node,
                    Err(refused) => {
                        let mut answer = refused.answer();
                        if matches!(refused, Unresolved::Unknown { .. }) {
                            answer["total_symbols_in_index"] =
                                json!(self.ast_index.total_symbols_count());
                        }
                        return Ok(answer);
                    }
                };

                let canonical = node.symbol_path.clone();
                let supertypes = self.ast_index.get_supertypes(&canonical);
                let implementors = self.ast_index.get_implementors(&canonical);
                let mut val = serde_json::to_value(&node)?;
                val["cas_ref"] = json!(node.cas_ref());
                val["cas_uri"] = json!(node.cas_slice_uri());
                if !supertypes.is_empty() {
                    val["supertypes"] = json!(supertypes);
                }
                if !implementors.is_empty() {
                    val["implementors"] = json!(implementors);
                }
                if let Some(slice) = self.ast_index.get_symbol_slice(&canonical, token_budget) {
                    val["context_slice"] = json!(slice);
                }
                self.attach_source_text(&mut val, &canonical, with_attributes);
                Ok(val)
            }

            "axiom_get_blast_radius" => {
                let name = match required_str(&args, "symbol_path") {
                    Ok(s) => s,
                    Err(e) => return Ok(json!({ "error": e })),
                };
                // Named for whichever spelling the caller sent, so the refusal
                // points at the key that is actually in their request.
                let depth_key = if args.get("depth").is_some() {
                    "depth"
                } else {
                    "max_depth"
                };
                let depth = match optional_count(&args, depth_key, 1) {
                    Ok(d) => d,
                    Err(e) => return Ok(json!({ "error": e })),
                };
                match self.resolve_symbol(name) {
                    Ok(node) => Ok(json!(
                        self.ast_index
                            .compute_blast_radius(&node.symbol_path, depth)
                    )),
                    Err(refused) => {
                        let mut answer = refused.answer();
                        answer["impacted_tests"] = json!([]);
                        answer["total_tests_in_repo"] = json!(self.ast_index.total_tests_count());
                        answer["pruned_test_percentage"] = json!(0.0);
                        Ok(answer)
                    }
                }
            }

            "axiom_eval_patch" => {
                let symbol = args
                    .get("symbol_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("anonymous");
                let snippet = match required_str(&args, "code_snippet") {
                    Ok(s) => s,
                    Err(e) => return Ok(json!({ "error": e })),
                };

                // The snippet is evaluated in the language of the file the
                // symbol was indexed from. Handing a Java symbol to rustc came
                // back with a syntax error that blamed the caller instead of
                // naming the real limit, so the extension travels with the call
                // and the engine picks the toolchain. A language with no
                // toolchain still refuses rather than guessing.
                //
                // An ambiguous name used to resolve to no language, and no
                // language means Rust, which is how `isOpen` in a repository
                // holding Java, Kotlin and JavaScript got compiled by rustc and
                // came back as a syntax error. Say the name matches several
                // things instead of picking a compiler on the caller's behalf.
                let indexed = match self.resolve_symbol(symbol) {
                    Ok(node) => Some(node),
                    Err(Unresolved::Unknown { .. }) => None,
                    Err(refused) => {
                        let ambiguous = matches!(refused, Unresolved::Ambiguous { .. });
                        let mut answer = json!({
                            "task_id": "eval_unresolved_symbol",
                            "status": "EVALUATOR_UNAVAILABLE",
                            "engine": "tier2_native",
                            "passed_checks_count": 0,
                            "failed_checks": [{
                                "symbol": symbol,
                                "error_type": if ambiguous { "AmbiguousSymbol" } else { "StaleReference" },
                                "expected": "one symbol, so its language is known",
                                "actual": refused.to_string(),
                                "hint": "Which language the snippet is evaluated in follows from which symbol was meant. Name that symbol by its full path."
                            }]
                        });
                        if let Some(candidates) = refused.answer().get("candidates") {
                            answer["candidates"] = candidates.clone();
                        }
                        return Ok(answer);
                    }
                };
                let language = indexed
                    .as_ref()
                    .and_then(|node| self.ast_index.language_of_symbol(&node.symbol_path));

                let edition = indexed
                    .as_ref()
                    .and_then(|node| self.ast_index.edition_of_symbol(&node.symbol_path));

                let mut report = self
                    .wasi_engine
                    .execute_eval_as(symbol, snippet, language.as_deref(), edition.as_deref())
                    .await?;

                if !matches!(report.status, CtopStatus::Passed) {
                    let ast_hash = indexed.as_ref().map(|n| n.hash.clone()).unwrap_or_default();
                    let mut fixes = Vec::new();
                    for diag in &report.diagnostics {
                        fixes.extend(self.find_matching_fixes(&ast_hash, &diag.message));
                    }
                    for failed in &report.failed_checks {
                        fixes.extend(self.find_matching_fixes(&ast_hash, &failed.error_type));
                        if let Some(act) = &failed.actual {
                            fixes.extend(self.find_matching_fixes(&ast_hash, act));
                        }
                    }
                    fixes.dedup_by(|a, b| {
                        a.fingerprint == b.fingerprint && a.patch_content == b.patch_content
                    });
                    report.suggested_fixes = fixes;
                }

                // Record the outcome so an attestation can be checked against a
                // run that genuinely happened, rather than against a task id the
                // caller made up.
                let passed = matches!(report.status, CtopStatus::Passed);
                self.verifications.write().unwrap().insert(
                    report.task_id.clone(),
                    Verification {
                        passed,
                        kind: "sandbox".to_string(),
                        detail: format!("axiom sandbox, engine {}", report.engine),
                        symbol: indexed
                            .map(|n| n.symbol_path)
                            .or_else(|| (symbol != "anonymous").then(|| symbol.to_string())),
                        // The snippet was run, not the file, so a change to the
                        // file since does not make this check any less true.
                        source: None,
                        reached: None,
                        started: None,
                    },
                );

                Ok(json!(report))
            }

            "axiom_attest_commit" => {
                let (prompt, symbol) = match (
                    required_str(&args, "prompt"),
                    required_line(&args, "symbol_path"),
                ) {
                    (Ok(prompt), Ok(symbol)) => (prompt, symbol),
                    (Err(e), _) | (_, Err(e)) => return Ok(json!({ "error": e })),
                };
                let subject = match self.subject(symbol) {
                    Ok(subject) => subject,
                    Err(refused) => return Ok(refused.answer()),
                };
                let agent_identity = match agent_identity_of(&args) {
                    Ok(i) => i,
                    Err(e) => return Ok(json!({ "error": e })),
                };
                let task_id = match args.get("ctop_task_id").and_then(|v| v.as_str()) {
                    Some(t) if !t.is_empty() => t,
                    _ => {
                        return Ok(json!({
                            "error": "ctop_task_id is required: an attestation must name the sandbox run it rests on"
                        }));
                    }
                };

                // The seal claims the change was verified in the sandbox. Issuing
                // one for a run this server never performed, or for one that
                // failed, would make that claim false, so both are refused.
                let verification = match self.verifications.read().unwrap().get(task_id) {
                    None => {
                        return Ok(json!({
                            "error": format!(
                                "no verification recorded for task {task_id:?}. Either run axiom_eval_patch and attest against the task_id it returns, or report an external check with axiom_record_verification"
                            )
                        }));
                    }
                    Some(v) if !v.passed => {
                        return Ok(json!({
                            "error": format!(
                                "verification {task_id:?} did not pass ({}); a record may only be issued for a check that succeeded",
                                v.detail
                            )
                        }));
                    }
                    Some(v) => v.clone(),
                };
                // The record holds the symbol's key and not the caller's shorter
                // name for it, which another symbol may answer to tomorrow.
                let symbol = subject.as_str();
                if let Err(why) = self.check_covers(&verification, symbol) {
                    return Ok(json!({
                        "error": format!("verification {task_id:?} cannot be attested: {why}")
                    }));
                }
                // With no file to look at, nothing was compared, and the record
                // must not read as if it had been.
                let mut detail = verification.detail.clone();
                if verification.started.is_some() && self.ast_index.file_of_symbol(symbol).is_none()
                {
                    detail.push_str(
                        "; the symbol is not in the index, so whether it changed since is unknown",
                    );
                }
                detail.push_str(&self.changed_below(&verification, symbol));

                let root = self.tree_crdt.compute_tree_merkle_root();

                // Link, seal, sign and append under one lock. The chain link has
                // to be known before the record is sealed, and the seal before it
                // is signed, so reading the tail and writing the record cannot be
                // two separate steps without a second agent slipping between them.
                let ledger_path = self.ledger_path();
                let _ledger_lock = match axiom_ast::IndexLock::acquire(&ledger_path) {
                    Ok(l) => l,
                    Err(e) => {
                        return Ok(json!({ "error": format!("could not lock the ledger: {e}") }));
                    }
                };
                let existing = match load_attestations_from(&ledger_path) {
                    Ok(records) => records,
                    Err(e) => return Ok(json!({ "error": e.to_string() })),
                };
                let previous_seal = existing.last().map(|a| a.seal.clone()).unwrap_or_default();

                // Two real Merkle roots the engine maintains, not a constant and
                // a slice of one. `parent_merkle_root` used to be the literal
                // `merkle_root_prev_77a1` on every record ever issued, and
                // `commit_merkle_root` the first eight hex of the CRDT root, so
                // a reader could not tell one attested state from another. The
                // AST index root is a digest over every indexed symbol and its
                // body hash, so it moves when the code the record is about
                // moves; the CRDT tree root is the multi-agent mutation state.
                // Both are covered by the seal.
                let code_root = self.ast_index.compute_merkle_root();
                let attestation = ProvenanceAttestation::generate(NewAttestation {
                    parent_merkle_root: &root,
                    commit_merkle_root: &code_root,
                    agent_identity: &agent_identity,
                    prompt,
                    symbol_path: symbol,
                    ctop_task_id: task_id,
                    verified_by: &verification.kind,
                    verification_detail: &detail,
                    previous_seal: &previous_seal,
                });

                // Sign when a key is configured. An unsigned record is still
                // worth writing; it just cannot say who issued it.
                let mut attestation = attestation;
                if let Some(key) = configured_signing_key()
                    && let Err(e) = attestation.sign_with(symbol, prompt, &key)
                {
                    return Ok(json!({
                        "error": format!("could not sign the record: {e}")
                    }));
                }

                // Persist it, or verification later has nothing to look up. An
                // append, not a whole-file rewrite: the chain was checked
                // against `previous_seal` above, under this lock.
                if let Err(e) = append_record(&ledger_path, &attestation) {
                    return Ok(json!({
                        "error": format!("could not record the attestation: {e}")
                    }));
                }

                let error_signature = args.get("error_signature").and_then(|v| v.as_str());
                let patch_content = args.get("patch_content").and_then(|v| v.as_str());
                let mut answer = json!(attestation);
                if let Some(err_sig) = error_signature {
                    let patch = patch_content.unwrap_or("");
                    let recorded = self.record_verified_fix(axiom_proto::VerifiedFixCandidate {
                        fingerprint: String::new(),
                        symbol_path: symbol.to_string(),
                        error_signature: err_sig.to_string(),
                        patch_content: patch.to_string(),
                        parent_ast_hash: root.clone(),
                        commit_ast_hash: code_root.clone(),
                        attestation_seal: attestation.seal.clone(),
                        verified_by: verification.kind.clone(),
                        timestamp: attestation.timestamp.clone(),
                    });
                    if let Err(e) = recorded {
                        answer["fix_not_recorded"] = json!(e.to_string());
                    }
                }

                Ok(answer)
            }

            "axiom_apply_mutation" => {
                let symbol = match required_str(&args, "symbol_path") {
                    Ok(s) => s,
                    Err(e) => return Ok(json!({ "error": e })),
                };
                let (speculative, commit_staged, rollback_staged) = match (
                    optional_flag(&args, "speculative", false),
                    optional_flag(&args, "commit_staged", false),
                    optional_flag(&args, "rollback_staged", false),
                ) {
                    (Ok(s), Ok(c), Ok(r)) => (s, c, r),
                    (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                        return Ok(json!({ "error": e }));
                    }
                };

                // Committing and discarding the same staged mutation are
                // opposites. Taking the rollback branch and reporting
                // ROLLED_BACK answered a request the caller did not make, and
                // did it by throwing their work away.
                if commit_staged && rollback_staged {
                    return Ok(json!({
                        "error": "commit_staged and rollback_staged are opposites; set one or the other, not both"
                    }));
                }

                let write_source = match optional_flag(&args, "write_source", false) {
                    Ok(w) => w,
                    Err(e) => return Ok(json!({ "error": e })),
                };
                if write_source {
                    // A source write is final: staging, committing and rolling
                    // back describe an in-memory overlay it never goes through.
                    if speculative || commit_staged || rollback_staged {
                        return Ok(json!({
                            "error": "write_source writes the file now; it cannot be combined with speculative, commit_staged or rollback_staged"
                        }));
                    }
                    let edit = match SourceEdit::from_args(&args) {
                        Ok(edit) => edit,
                        Err(e) => return Ok(json!({ "error": e })),
                    };
                    let node_id = args.get("node_id").and_then(|v| v.as_str());
                    let agent = match agent_identity_of(&args) {
                        Ok(a) => a,
                        Err(e) => return Ok(json!({ "error": e })),
                    };
                    return Ok(self.write_source(symbol, &edit, node_id, &agent));
                }
                for only in ["edit", "with_attributes"] {
                    if args.get(only).is_some_and(|v| !v.is_null()) {
                        return Ok(json!({
                            "error": format!("{only} is about the symbol's source file, so it needs write_source set to true")
                        }));
                    }
                }

                // One key for the symbol whichever name was sent, or a mutation
                // under a short name adds a second symbol beside the real one.
                let symbol = match self.subject(symbol) {
                    Ok(key) => key,
                    Err(refused) => return Ok(refused.answer()),
                };

                if rollback_staged {
                    let Some(entry) = self.staged_mutations.write().unwrap().remove(&symbol) else {
                        return Ok(json!({
                            "error": format!("No staged mutation found to rollback for '{symbol}'")
                        }));
                    };
                    self.ast_index.restore_symbol(&symbol, entry.original);
                    return Ok(json!({
                        "status": "ROLLED_BACK",
                        "symbol_path": symbol,
                        "message": format!("Staged mutation for '{symbol}' was rolled back")
                    }));
                }

                if commit_staged {
                    let staged = self.staged_mutations.read().unwrap().get(&symbol).cloned();
                    let Some(entry) = staged else {
                        return Ok(json!({
                            "error": format!("No staged mutation found to commit for '{symbol}'")
                        }));
                    };
                    let answer =
                        self.record_mutation(&symbol, &entry.node_id, &entry.content, "COMMITTED");
                    self.unstage_if_recorded(&symbol, &answer);
                    return Ok(answer);
                }

                let content = match args.get("content").and_then(|v| v.as_str()) {
                    Some(c) => c,
                    None => {
                        return Ok(json!({
                            "error": "content parameter missing for mutation (specify content, or commit_staged / rollback_staged)"
                        }));
                    }
                };
                let node_id = args
                    .get("node_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&symbol);

                if speculative {
                    let mut staged = self.staged_mutations.write().unwrap();
                    // Staging twice is still one thing to undo.
                    let original = match staged.remove(&symbol) {
                        Some(earlier) => earlier.original,
                        None => self.ast_index.get_symbol(&symbol),
                    };
                    self.ast_index.set_content(&symbol, content);
                    staged.insert(
                        symbol.clone(),
                        StagedMutation {
                            node_id: node_id.to_string(),
                            symbol_path: symbol.clone(),
                            content: content.to_string(),
                            original,
                            timestamp: std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs(),
                        },
                    );
                    return Ok(json!({
                        "status": "STAGED",
                        "symbol_path": symbol,
                        "node_id": node_id,
                        "speculative": true,
                        "staged_count": staged.len(),
                        "note": "Mutation staged in-memory. Call axiom_apply_mutation with commit_staged: true to persist or rollback_staged: true to discard."
                    }));
                }

                let answer = self.record_mutation(&symbol, node_id, content, "APPLIED");
                self.unstage_if_recorded(&symbol, &answer);
                Ok(answer)
            }

            "axiom_record_verification" => {
                let (task_id, command) = match (
                    required_line(&args, "task_id"),
                    required_str(&args, "command"),
                ) {
                    (Ok(task_id), Ok(command)) => (task_id, command),
                    (Err(e), _) | (_, Err(e)) => return Ok(json!({ "error": e })),
                };
                let passed = match args.get("passed").and_then(|v| v.as_bool()) {
                    Some(p) => p,
                    None => {
                        return Ok(json!({
                            "error": "passed is required and must be true or false: a verification with no outcome is not one"
                        }));
                    }
                };
                let mut verifications = self.verifications.write().unwrap();
                // Reporting over an outcome axiom saw for itself would let a
                // failed run be attested on an agent's word, under its own id.
                if let Some(seen) = verifications.get(task_id)
                    && seen.kind != "reported"
                {
                    return Ok(json!({
                        "error": format!(
                            "axiom ran {task_id:?} itself and recorded that it {}. Report a different check under a task_id of its own",
                            if seen.passed { "passed" } else { "did not pass" }
                        )
                    }));
                }
                verifications.insert(
                    task_id.to_string(),
                    Verification {
                        passed,
                        kind: "reported".to_string(),
                        detail: on_one_line(command),
                        symbol: None,
                        source: None,
                        reached: None,
                        started: None,
                    },
                );
                drop(verifications);

                Ok(json!({
                    "task_id": task_id,
                    "passed": passed,
                    "recorded_as": "reported",
                    "note": "Axiom did not run this. The provenance record will say the outcome was reported by the agent, not observed by axiom."
                }))
            }

            "axiom_search_regex" => {
                // A blank query matches every line, so accepting one answered
                // "show me the repository" to a caller who had asked nothing.
                let query = match required_str(&args, "query") {
                    Ok(q) => q,
                    Err(e) => return Ok(json!({ "error": e, "matches": [], "matches_count": 0 })),
                };
                let max = match optional_count(&args, "max_results", 20) {
                    Ok(n) => n,
                    Err(e) => return Ok(json!({ "error": e, "matches": [], "matches_count": 0 })),
                };
                let requested = args
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("literal");

                let mode = match SearchMode::parse(requested) {
                    Ok(m) => m,
                    Err(e) => return Ok(json!({ "error": e, "query": query })),
                };

                // A pattern that does not compile is reported as such. Retrying it
                // as a literal would answer a question the caller did not ask.
                let found = match self.ast_index.search_tree(query, mode, max) {
                    Ok(found) => found,
                    Err(e) => {
                        return Ok(
                            json!({ "error": e, "query": query, "mode_requested": requested }),
                        );
                    }
                };
                // Nothing was found where nothing was read reads as "there is no such text".
                if found.files == 0
                    && let Some(why) = self.nothing_to_go_by()
                {
                    return Ok(json!({ "error": why, "query": query }));
                }
                let mut answer = json!({
                    "query": query,
                    "mode_requested": requested,
                    "mode_applied": found.mode.as_str(),
                    "matches_count": found.matches.len(),
                    "matches": found.matches
                });
                if found.more {
                    answer["more_matches"] = json!(true);
                }
                if found.matches.is_empty() {
                    answer["searched_files"] = json!(found.files);
                    answer["not_searched"] = json!(found.not_searched);
                }
                for (name, left_out) in [
                    ("too_large", found.too_large),
                    ("withheld_files", found.withheld),
                    ("directories_not_searched", found.directories),
                ] {
                    if !left_out.is_empty() {
                        answer[name] = first_of(left_out);
                    }
                }
                Ok(answer)
            }

            "axiom_affected_tests" => {
                let since = match args.get("since") {
                    None | Some(Value::Null) => "HEAD",
                    Some(_) => match required_line(&args, "since") {
                        Ok(since) => since,
                        Err(e) => return Ok(json!({ "error": e })),
                    },
                };
                let workspace = self.axiom_dir.parent();
                let workspace = workspace.unwrap_or(std::path::Path::new("."));
                let found = crate::Affected::since_beside(workspace, since, &self.ast_index);
                Ok(match found {
                    Ok(affected) => affected.answer(),
                    Err(why) => json!({ "error": why }),
                })
            }

            "axiom_quick_tests" => {
                let list = match args.get("tests") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(all)) if all.iter().all(Value::is_string) => {
                        let names = all.iter().filter_map(Value::as_str);
                        names.map(str::to_string).collect()
                    }
                    Some(_) => return Ok(json!({ "error": "tests must be a list of names" })),
                };
                let line = |name: &str| match args.get(name) {
                    None | Some(Value::Null) => Ok(None),
                    Some(_) => required_line(&args, name).map(Some),
                };
                let (since, command) = match (line("since"), line("test_command")) {
                    (Ok(since), Ok(command)) => (since, command),
                    (Err(e), _) | (_, Err(e)) => return Ok(json!({ "error": e })),
                };
                let workspace = self.axiom_dir.parent();
                let asked = crate::Asked {
                    dir: workspace.unwrap_or(std::path::Path::new(".")),
                    tests: list,
                    since: since.unwrap_or("HEAD"),
                    command,
                    timeout: test_timeout(),
                };
                let said =
                    crate::Quick::of(&asked, &self.ast_index).and_then(|quick| quick.run(false));
                Ok(match said {
                    Ok(said) => said.answer,
                    Err(why) => json!({ "error": why }),
                })
            }

            "axiom_run_tests" => {
                let command = match required_str(&args, "command") {
                    Ok(c) => c.to_string(),
                    Err(e) => return Ok(json!({ "error": e })),
                };
                let task_id = match args.get("task_id") {
                    None | Some(Value::Null) => axiom_vmm::native::next_task_id("test_run"),
                    Some(_) => match required_line(&args, "task_id") {
                        Ok(id) => id.to_string(),
                        Err(e) => return Ok(json!({ "error": e })),
                    },
                };
                let symbol = match args.get("symbol_path") {
                    None | Some(Value::Null) => None,
                    Some(_) => {
                        let name = match required_line(&args, "symbol_path") {
                            Ok(name) => name,
                            Err(e) => return Ok(json!({ "error": e })),
                        };
                        match self.subject(name) {
                            Ok(subject) => Some(subject),
                            Err(refused) => return Ok(refused.answer()),
                        }
                    }
                };
                // Read before the run: an edit that lands during it was not
                // necessarily seen by the tests.
                let source = symbol
                    .as_deref()
                    .and_then(|s| self.source_and_what_is_above(s).ok());
                let reached = symbol.as_deref().map(|s| self.reached_from(s));

                let started = std::time::SystemTime::now();

                // Whatever this run establishes replaces what the id stood for.
                // Until it does, and if it never does, the id stands for a run
                // that did not pass, and not for one nobody has heard of.
                let outcome = |passed: bool, detail: String| Verification {
                    passed,
                    kind: "executed".to_string(),
                    detail,
                    symbol: symbol.clone(),
                    source: source.clone(),
                    reached: reached.clone(),
                    started: Some(started),
                };
                let record = |outcome: Verification| {
                    self.verifications
                        .write()
                        .unwrap()
                        .insert(task_id.clone(), outcome);
                };
                record(outcome(
                    false,
                    format!(
                        "axiom ran: {}, which established nothing",
                        on_one_line(&command)
                    ),
                ));

                // Run in the workspace the index describes: the parent of the
                // `.axiom` directory, so the project's own test runner sees its
                // own tree.
                let workspace = self
                    .axiom_dir
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| std::path::PathBuf::from("."));

                // Through the shell, so a full command line with arguments works
                // as written. run_with_timeout confines the environment, so the
                // command cannot read the signing key, and ends the whole
                // process tree if it outruns the deadline.
                let mut cmd = if cfg!(windows) {
                    let mut c = std::process::Command::new("cmd");
                    c.args(["/C", &command]);
                    c
                } else {
                    let mut c = std::process::Command::new("sh");
                    c.args(["-c", &command]);
                    c
                };
                cmd.current_dir(&workspace);

                let done = match axiom_vmm::native::run_with_timeout(cmd, test_timeout()) {
                    Ok(d) => d,
                    Err(e) => {
                        return Ok(json!({
                            "error": format!("could not run the test command: {e}")
                        }));
                    }
                };

                if done.timed_out {
                    // A run that was killed says nothing about whether the tests
                    // would have passed, so it is not recorded as a verification.
                    return Ok(json!({
                        "task_id": task_id,
                        "status": "TIMEOUT",
                        "passed": false,
                        "note": format!(
                            "the command was killed after {}s; raise AXIOM_TEST_TIMEOUT_SECS if the suite is genuinely slow. Nothing was recorded.",
                            test_timeout().as_secs()
                        )
                    }));
                }

                let executed = axiom_vmm::test_count::tests_executed(&format!(
                    "{}\n{}",
                    done.stdout, done.stderr
                ));
                let tail = |s: &str| {
                    s.lines()
                        .rev()
                        .take(40)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<Vec<_>>()
                        .join("\n")
                };

                if done.succeeded() && executed == Some(0) {
                    return Ok(json!({
                        "task_id": task_id,
                        "status": "NO_TESTS_RAN",
                        "passed": false,
                        "tests_executed": 0,
                        "command": command,
                        "stdout": tail(&done.stdout),
                        "stderr": tail(&done.stderr),
                        "note": "The command succeeded and its output says that no test ran, so nothing was checked and nothing was recorded. A filter that matches no test does this; check the names against impacted_tests from axiom_get_blast_radius."
                    }));
                }

                // Recorded as "executed": axiom ran it and saw the exit code, so
                // it can vouch for the outcome, unlike a "reported" check.
                let passed = done.succeeded();
                let count = match executed {
                    Some(1) => "1 test".to_string(),
                    Some(n) => format!("{n} tests"),
                    None => "no test count in its output".to_string(),
                };
                let about = match (&symbol, &source) {
                    (None, _) => ", no symbol named",
                    (Some(_), None) => ", source not found",
                    _ => "",
                };
                record(outcome(
                    passed,
                    format!("axiom ran: {} ({count}{about})", on_one_line(&command)),
                ));

                Ok(json!({
                    "task_id": task_id,
                    "status": if passed { "PASSED" } else { "FAILED" },
                    "passed": passed,
                    "tests_executed": executed,
                    "recorded_as": "executed",
                    "command": command,
                    "stdout": tail(&done.stdout),
                    "stderr": tail(&done.stderr),
                    "note": "Axiom ran this command and observed its exit code. A provenance record issued against this task will say the outcome was executed by axiom."
                }))
            }

            _ => anyhow::bail!("Unknown tool: {}", tool_name),
        }
    }
}
