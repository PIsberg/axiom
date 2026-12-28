//! Whether a verdict cache could be built on this dependency graph.
//!
//! The blast radius answers "what could this change break?" A cache asks the
//! other question, "what changed since the last run?", and the two are the same
//! graph read in opposite directions. If a test's forward closure is unchanged,
//! its previous verdict is still valid and neither the test nor the compilation
//! behind it has to happen again.
//!
//! Nothing here caches anything. The point is to measure whether the graph is
//! precise enough to key a cache on, before anything relies on it. The failure
//! being guarded against is specific: an under-approximated closure produces a
//! stable hash for a test whose real dependency changed, and the cache then
//! reports PASSED for code that was never run. That is the same wrong answer
//! `EvaluatorUnavailable` exists to prevent, with a longer reach, because a
//! stale green survives across sessions.

use axiom_ast::{AstIndex, EnvironmentKey};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("axiom-cache-{}-{}-{}", tag, std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the test directory");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, name: &str, body: &str) {
        std::fs::write(self.0.join(name), body).expect("write the fixture file");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scan(dir: &TempDir) -> AstIndex {
    let index = AstIndex::new();
    index.scan_directory(dir.path()).expect("scan the fixture");
    index
}

/// The property a cache is built on: touching something a test depends on has
/// to disturb that test's key.
///
/// This is the one that must never regress. If the hash can stay still while a
/// dependency moves, every cached verdict behind it is a claim about code that
/// was not run.
#[test]
fn editing_a_dependency_changes_the_hash_of_the_test_that_uses_it() {
    let dir = TempDir::new("sound");
    // The dependency and the test live in different files on purpose. With both
    // in one file, editing the dependency also changes the test's own node hash,
    // and the assertion below would pass with the closure walk removed entirely.
    // Splitting them means only a followed edge can explain a changed key.
    dir.write(
        "gate.rs",
        // Multi-line on purpose. With the body on the declaration line this
        // test passed while the property it asserts was false: a hash covered
        // the declaration only, so editing a real function moved nothing.
        // That is #40, and this is the shape that would have caught it.
        "pub fn is_open(depth: i32) -> bool {\n    depth > 0\n}\n",
    );
    dir.write(
        "gate_test.rs",
        "#[test]\nfn test_gate_opens() { assert!(is_open(1)); }\n",
    );

    let index = scan(&dir);
    let closure = index
        .forward_closure("test_gate_opens", AstIndex::CLOSURE_DEPTH)
        .expect("the test is indexed");
    assert!(
        closure.reachable.iter().any(|r| r.ends_with("is_open")),
        "the fixture only means something if the edge to is_open was resolved; \
         without it this test would pass on an unchanged hash for the wrong \
         reason: {closure:?}"
    );

    let before = index
        .closure_hash("test_gate_opens", &EnvironmentKey::uncovered())
        .expect("the fixture resolves completely, so it has a key");

    // Only the dependency's body changes. The test file is not touched.
    dir.write(
        "gate.rs",
        "pub fn is_open(depth: i32) -> bool {\n    depth > 100\n}\n",
    );

    let after = scan(&dir)
        .closure_hash("test_gate_opens", &EnvironmentKey::uncovered())
        .expect("still resolves");

    assert_ne!(
        before, after,
        "the test calls is_open and its body changed, so a cache keyed on this \
         hash would have skipped a test that now fails"
    );
}

/// The property that makes a cache worth having: an unrelated edit must leave
/// the key alone, or nothing is ever reused and the cache is a slower way of
/// running everything.
#[test]
fn editing_an_unrelated_symbol_leaves_the_hash_alone() {
    let dir = TempDir::new("stable");
    dir.write(
        "gate.rs",
        "pub fn is_open(depth: i32) -> bool { depth > 0 }\n\
         #[test]\n\
         fn test_gate_opens() { assert!(is_open(1)); }\n",
    );
    dir.write("unrelated.rs", "pub fn untouched_helper() -> i32 { 1 }\n");

    let before = scan(&dir)
        .closure_hash("test_gate_opens", &EnvironmentKey::uncovered())
        .expect("has a key");

    dir.write("unrelated.rs", "pub fn untouched_helper() -> i32 { 42 }\n");

    let after = scan(&dir)
        .closure_hash("test_gate_opens", &EnvironmentKey::uncovered())
        .expect("still has a key");

    assert_eq!(
        before, after,
        "nothing the test reaches was touched, so its verdict is still valid"
    );
}

/// An unresolved dependency name means the closure does not cover everything the
/// An ambiguous name is over-approximated, not guessed.
///
/// The direction of the guess is the whole argument. For the blast radius, a
/// wrong extra edge costs one unnecessary test run. For a cache key, a missing
/// edge means a test is skipped on the strength of a key that did not cover what
/// changed, and a stale pass is reported for code that never ran. The two
/// mechanisms read the same graph and want opposite biases from it.
///
/// So every candidate is taken. Picking the nearest one, by file or directory,
/// was the obvious alternative and is unsafe for exactly this reason: a wrong
/// pick produces a key that looks complete and omits the dependency that moved.
#[test]
fn an_ambiguous_name_takes_every_candidate_rather_than_choosing_one() {
    let dir = TempDir::new("ambiguous");
    // Two definitions of `shared_helper`, so a reference to it picks neither.
    dir.write("one.rs", "pub fn shared_helper() -> i32 { 1 }\n");
    dir.write("two.rs", "pub fn shared_helper() -> i32 { 2 }\n");
    dir.write(
        "user_test.rs",
        "#[test]\nfn test_uses_ambiguous() { assert_eq!(shared_helper(), 1); }\n",
    );

    let index = scan(&dir);
    let closure = index
        .forward_closure("test_uses_ambiguous", AstIndex::CLOSURE_DEPTH)
        .expect("the test is indexed");

    let (name, candidates) = closure
        .over_approximated
        .iter()
        .find(|(n, _)| n.contains("shared_helper"))
        .expect(
            "the fixture defines shared_helper twice and only means something if \
             that name came back ambiguous",
        );
    assert_eq!(
        *candidates, 2,
        "both definitions of {name} must be taken, not one of them chosen"
    );
    assert!(!closure.is_precise(), "{closure:?}");

    // Both definitions are in the closure, so editing either one moves the key.
    // That is what makes over-approximation safe, and it is the property that
    // choosing the nearest candidate would break.
    let reached: Vec<&String> = closure
        .reachable
        .iter()
        .filter(|r| r.contains("shared_helper"))
        .collect();
    assert_eq!(
        reached.len(),
        2,
        "both definitions must be reachable: {closure:?}"
    );
    assert!(
        reached.iter().any(|r| r.contains("one.rs"))
            && reached.iter().any(|r| r.contains("two.rs")),
        "the closure must span both files, or one of them was silently preferred: {reached:?}"
    );

    // And it is still keyable. Ambiguity costs precision, not the key.
    let environment = EnvironmentKey::of(dir.path(), &["rustc=test".to_string()]);
    let before = index
        .closure_hash("test_uses_ambiguous", &environment)
        .expect("over-approximation must not block a key");

    // Editing the definition the test does not obviously mean must still move
    // the key, because nothing established which one it meant.
    dir.write("two.rs", "pub fn shared_helper() -> i32 { 22 }\n");
    let after = scan(&dir)
        .closure_hash("test_uses_ambiguous", &environment)
        .expect("still keyable");

    assert_ne!(
        before, after,
        "editing either candidate has to move the key; if it does not, a cache \
         would skip a test whose dependency changed"
    );
}

/// A name from outside the tree does not block a key, and still changes it.
///
/// This is what #17 changed. Before it, an out-of-tree name counted the same as
/// an ambiguous one, so every test importing anything was unkeyable, which was
/// every test: the audit reported 0 usable keys out of 52. The index was never
/// going to hold `std` or `anyhow`, and what those names mean is pinned by the
/// environment rather than by this tree.
///
/// Two things have to hold for that to be safe. Which outside names a test
/// reaches is an input, so adding an import must move the key. And what sits
/// behind them is the environment's business, so a different environment must
/// move it too.
#[test]
fn an_out_of_tree_name_is_covered_rather_than_treated_as_a_gap() {
    let dir = TempDir::new("outside");
    dir.write(
        "user.rs",
        "use some_external_crate::Thing;\npub fn uses_outside_world() -> bool { Thing::is_open() }\n",
    );
    dir.write(
        "user_test.rs",
        "#[test]\nfn test_reaches_outside() { assert!(uses_outside_world()); }\n",
    );

    let index = scan(&dir);
    let closure = index
        .forward_closure("uses_outside_world", AstIndex::CLOSURE_DEPTH)
        .expect("the symbol is indexed");

    assert!(
        !closure.outside.is_empty(),
        "the fixture imports a crate that is not in the index and only means \
         something if that name landed in `outside`: {closure:?}"
    );
    assert!(
        closure.is_precise(),
        "nothing here is ambiguous: {closure:?}"
    );

    // An out-of-tree name is safe only while something pins what it means. With
    // nothing covering the environment, nothing does, so the key is refused: it
    // would otherwise stay stable across the dependency upgrade that changed the
    // answer. This is the one thing that still refuses a key.
    assert!(
        index
            .closure_hash("uses_outside_world", &EnvironmentKey::uncovered())
            .is_none(),
        "a name from outside the tree must not be keyed against an environment          that covers nothing: {closure:?}"
    );

    let environment = EnvironmentKey::of(dir.path(), &["rustc=some-version".to_string()]);
    let keyed = index
        .closure_hash("uses_outside_world", &environment)
        .expect("a covered environment makes an out-of-tree name keyable");

    // A different environment is a different verdict. Without this, folding
    // out-of-tree names in would be a hole rather than a coverage decision: a
    // dependency upgrade would leave every cached verdict standing.
    let upgraded = EnvironmentKey::of(dir.path(), &["rustc=some-other-version".to_string()]);
    let rekeyed = index
        .closure_hash("uses_outside_world", &upgraded)
        .expect("still keyable");

    assert_ne!(
        keyed, rekeyed,
        "the environment is what covers these names, so changing it has to \
         invalidate every verdict that rested on it"
    );
}

/// The audit reports what a cache would have decided, and reports it as counts
/// rather than as a verdict.
#[test]
fn the_audit_counts_both_directions_of_disagreement() {
    let dir = TempDir::new("audit");
    dir.write(
        "gate.rs",
        "pub fn is_open(depth: i32) -> bool { depth > 0 }\n\
         #[test]\n\
         fn test_gate_opens() { assert!(is_open(1)); }\n",
    );
    dir.write(
        "other.rs",
        "pub fn unrelated_thing() -> i32 { 7 }\n\
         #[test]\n\
         fn test_other_thing() { assert_eq!(unrelated_thing(), 7); }\n",
    );

    let index = scan(&dir);
    let audit = index.audit_cache(&EnvironmentKey::uncovered(), 1, 5);

    assert_eq!(audit.tests_in_index, 2, "{audit:?}");
    assert!(audit.symbols_audited > 0, "{audit:?}");

    // Whatever the numbers are, they have to be internally consistent: every
    // example named must be counted, and the rate must not be reported when
    // there was nothing to decide.
    assert!(
        audit.tests_with_a_key <= audit.tests_in_index,
        "more keys than tests: {audit:?}"
    );
    assert!(
        audit.tests_with_precise_closure <= audit.tests_in_index,
        "more precise closures than tests: {audit:?}"
    );
    assert!(
        audit.wrongly_skipped_examples.len() <= audit.would_wrongly_skip,
        "an example was named that was not counted: {audit:?}"
    );
    match audit.agreement_rate() {
        Some(rate) => assert!((0.0..=1.0).contains(&rate), "{audit:?}"),
        None => assert_eq!(
            audit.agreements + audit.would_wrongly_skip + audit.would_run_unselected,
            0,
            "a rate of None must mean there were no decisions: {audit:?}"
        ),
    }
}

/// A method depends on the type that encloses it.
///
/// Containment is not a call, so nothing recorded it as an edge and the closure
/// of a test method did not contain its own class. The blast radius does select
/// that test when the class changes, correctly, so the two disagreed and a cache
/// keyed on the closure would have skipped a test whose class had moved.
///
/// Found by running the audit on a second tree. It did not appear on the
/// repository the audit was written in, which is the argument for running it
/// somewhere else before trusting a zero.
#[test]
fn a_method_closure_contains_the_type_that_encloses_it() {
    let dir = TempDir::new("containment");
    dir.write(
        "billing.py",
        "def compute_total(items):\n\
         \x20   return sum(items)\n\
         \n\
         class BillingTest:\n\
         \x20   def test_total(self):\n\
         \x20       assert compute_total([1, 2]) == 3\n",
    );

    let index = scan(&dir);
    let closure = index
        .forward_closure("test_total", AstIndex::CLOSURE_DEPTH)
        .expect("the test method is indexed");

    assert!(
        closure
            .reachable
            .iter()
            .any(|r| r.ends_with("::BillingTest")),
        "the enclosing class must be in the closure, or editing it leaves the \
         test's key unmoved: {closure:?}"
    );
}

/// A `crate::` path names something in this tree, so failing to match one must
/// not be read as a crate from outside.
///
/// `crate::auth::validate_token` was filed as outside and folded into the
/// environment key. An in-tree dependency covered by the environment is the
/// unsound direction: editing it would not move the key. It was harmless in the
/// fixture that found it only because the same test also called the function by
/// its bare name, and nothing guarantees that.
#[test]
fn an_in_crate_path_resolves_here_rather_than_counting_as_outside() {
    let dir = TempDir::new("cratepath");
    dir.write(
        "auth.rs",
        "pub fn validate_token(token: &str) -> bool { token.len() > 10 }\n",
    );
    // It is not called, so there is no `validate_token(` to go by, which is the
    // case that was silently unsound.
    dir.write(
        "auth_test.rs",
        "use crate::auth::validate_token;\n\
         \n\
         #[test]\n\
         fn test_uses_only_the_path() {\n\
         \x20   assert!(tokens().any(validate_token));\n\
         }\n",
    );

    let index = scan(&dir);
    let closure = index
        .forward_closure("test_uses_only_the_path", AstIndex::CLOSURE_DEPTH)
        .expect("the test is indexed");

    assert!(
        !closure
            .outside
            .iter()
            .any(|o| o.contains("crate::auth::validate_token")),
        "a crate:: path is in this tree and must not be charged to the \
         environment: {closure:?}"
    );
    assert!(
        closure
            .reachable
            .iter()
            .any(|r| r.ends_with("::validate_token")),
        "it must resolve to the symbol it names: {closure:?}"
    );
}

/// The fallback must not reach further than it should.
///
/// Matching any dotted or colonned name by its last segment would let
/// `anyhow::Result` bind to a local `Result` and stop being covered by the
/// environment key, which is the same unsoundness pointing the other way. Only
/// `crate::`, `self::` and `super::` say "in this tree".
#[test]
fn an_external_path_is_still_charged_to_the_environment() {
    let dir = TempDir::new("external");
    dir.write("result.rs", "pub struct Result {}\n");
    dir.write(
        "user.rs",
        "use anyhow::Result;\n\
         \n\
         #[test]\n\
         fn test_uses_anyhow() -> Result<()> {\n\
         \x20   Ok(())\n\
         }\n",
    );

    let index = scan(&dir);
    let closure = index
        .forward_closure("test_uses_anyhow", AstIndex::CLOSURE_DEPTH)
        .expect("the test is indexed");

    assert!(
        closure.outside.iter().any(|o| o.contains("anyhow")),
        "a crate outside the tree must stay outside even when a local symbol \
         shares its last segment: {closure:?}"
    );
}

/// Which languages that holds for must not depend on how each one is read.
///
/// Go and Rust are resolved by what their own imports say, and the first version of
/// that dropped a name as soon as it led out of the tree. Nothing was then left to
/// refuse a key by, and one was given that no upgrade of a library moves.
#[test]
fn no_language_is_keyed_without_what_it_uses_from_outside() {
    for (file, text) in [
        (
            "a_test.rs",
            "use far::Gate;\n#[test]\nfn test_a() { Gate::open(); }\n",
        ),
        ("b_test.rs", "#[test]\nfn test_a() { far::gate::open(); }\n"),
        ("c_test.rs", "#[test]\nfn test_a() { far::gate!(); }\n"),
        (
            "d_test.rs",
            "use far::*;\n#[test]\nfn test_a() { open(); }\n",
        ),
        (
            "e_test.rs",
            "use far::Opens as _;\n#[test]\nfn test_a() { 1.open(); }\n",
        ),
        (
            "f_test.rs",
            "use far::*;\n#[test]\nfn test_a() { gate!(); }\n",
        ),
        (
            "g_test.rs",
            "#[test]\nfn test_a() { use far::Opens; [1].open(); }\n",
        ),
        (
            "a_test.go",
            "package a\n\nimport (\n\t\"far.org/gate\"\n\t\"testing\"\n)\n\nfunc TestA(t *testing.T) { gate.Open() }\n",
        ),
        (
            "test_a.py",
            "from far import gate\n\ndef test_a():\n    gate.open()\n",
        ),
        (
            "a.test.ts",
            "import { gate } from 'far';\ntest('a', () => { gate.open(); });\n",
        ),
        (
            "ATest.java",
            "import far.Gate;\nclass ATest {\n    @Test void a() { Gate.open(); }\n}\n",
        ),
    ] {
        let dir = TempDir::new("languages");
        dir.write(file, text);
        let index = scan(&dir);
        let tests = index.test_closures();
        assert_eq!(tests.len(), 1, "{file}: {tests:?}");
        for (test, closure) in tests {
            assert!(!closure.outside.is_empty(), "{file}: {closure:?}");
            let key = index.closure_hash(&test, &EnvironmentKey::uncovered());
            assert!(key.is_none(), "{file}: {closure:?}");
        }
    }
}

/// Behind the selector, a cache saves exactly what it unsafely skips.
///
/// Layered on blast-radius selection, a test runs when the selector picks it and
/// its key moved. So the work the cache removes is the pairs where the selector
/// picks it and the key did not: `would_wrongly_skip`, the same number the
/// safety argument turns on.
///
/// The consequence is worth stating as a test rather than as a comment, because
/// it decides whether the feature is worth building. On this design a cache
/// behind the selector cannot save anything without disagreeing with it, and
/// every disagreement is a test the selector says must run. A zero is both
/// "provably safe" and "provably pointless", and the two cannot be separated by
/// making the graph more precise.
#[test]
fn behind_the_selector_saving_and_unsafety_are_the_same_number() {
    let dir = TempDir::new("utility");
    dir.write(
        "gate.rs",
        "pub fn is_open(depth: i32) -> bool { depth > 0 }\n",
    );
    dir.write(
        "gate_test.rs",
        "#[test]\nfn test_gate_opens() { assert!(is_open(1)); }\n",
    );
    dir.write(
        "other_test.rs",
        "#[test]\nfn test_unrelated() { assert!(true); }\n",
    );

    let index = scan(&dir);
    let audit = index.audit_cache(&EnvironmentKey::uncovered(), 1, 5);

    assert_eq!(
        audit.tests_saved_behind_the_selector(),
        audit.would_wrongly_skip,
        "these are one quantity; if they ever differ, the reasoning in the doc \
         about why the cache cannot pay for itself behind the selector is wrong \
         and must be redone: {audit:?}"
    );
}

/// The cache's own answer has to be reported, or only its safety is visible.
///
/// A run driven by the cache alone is the case selection cannot serve: a merge
/// or a pull, where nothing names the change as a symbol. That number is the
/// only argument for building the thing, so it must not be inferable-in-theory
/// and absent-in-practice.
#[test]
fn the_audit_reports_what_a_cache_driven_run_would_cost() {
    let dir = TempDir::new("cost");
    dir.write(
        "gate.rs",
        "pub fn is_open(depth: i32) -> bool { depth > 0 }\n",
    );
    dir.write(
        "gate_test.rs",
        "#[test]\nfn test_gate_opens() { assert!(is_open(1)); }\n",
    );

    let index = scan(&dir);
    let audit = index.audit_cache(&EnvironmentKey::uncovered(), 1, 5);

    let cached = audit
        .mean_tests_per_cache_run()
        .expect("symbols were audited, so there is an answer");
    let selected = audit.mean_tests_per_selected_run().expect("same");

    assert!(
        cached >= selected,
        "a cache that ran fewer tests than the selector would be skipping some \
         the selector demands, which is the unsound direction: {audit:?}"
    );
    assert!(
        cached <= audit.tests_in_index as f64,
        "a run cannot contain more tests than exist: {audit:?}"
    );
}

/// A node's hash covers the body, not only the declaration line.
///
/// This was #40, and it defeated the cache at its foundation. `closure_hash` is
/// a digest over node hashes, so a body that changes without moving its node's
/// hash leaves the key where it was: a cache would report a pass for code that
/// changed, past every guard, because the closure still looks complete.
///
/// The one test that guarded the property could not see it. Its fixture was a
/// one-line function whose body sits on the declaration line, so the hash moved
/// for the wrong reason and the assertion held while the property was false.
#[test]
fn editing_a_body_moves_the_hash_even_when_the_declaration_does_not_change() {
    let dir = TempDir::new("bodyhash");
    dir.write(
        "m.rs",
        "pub fn multi_line(depth: i32) -> bool {\n    depth > 0\n}\n",
    );
    let before = scan(&dir).get_symbol("multi_line").expect("indexed").hash;

    // Only the body changes. The declaration line is byte-for-byte the same.
    dir.write(
        "m.rs",
        "pub fn multi_line(depth: i32) -> bool {\n    depth > 999\n}\n",
    );
    let after = scan(&dir).get_symbol("multi_line").expect("indexed").hash;

    assert_ne!(
        before, after,
        "the declaration is identical, so if the hash does not move it is not \
         covering what the function does"
    );
}

/// The body was looked for on the lines after the declaration's first one, so a
/// parameter list wrapped by a formatter ended it before it began, and of two
/// declarations under one key only the last was covered.
#[test]
fn editing_a_body_moves_the_hash_however_the_declaration_is_written() {
    let cases = [
        (
            "wrapped.rs",
            "pub fn target(\n    first: u32,\n) -> u32 {\n    1\n}\n",
        ),
        (
            "where.rs",
            "pub fn target<T>(first: T) -> u32\nwhere\n    T: Copy,\n{\n    1\n}\n",
        ),
        ("wrapped.py", "def target(\n    first,\n):\n    return 1\n"),
        (
            "wrapped.ts",
            "export function target(\n  first: number,\n): number {\n  return 1;\n}\n",
        ),
        (
            "wrapped.go",
            "package p\n\nfunc target(\n\tfirst int,\n) int {\n\treturn 1\n}\n",
        ),
        (
            "Wrapped.java",
            "class Wrapped {\n    public int target(\n        int first\n    ) {\n        return 1;\n    }\n}\n",
        ),
        (
            "Allman.java",
            "class Allman {\n    @Deprecated\n    public int target(\n        int first)\n    {\n        return 1;\n    }\n}\n",
        ),
        (
            "Overload.java",
            "class Overload {\n    public int target() {\n        return 1;\n    }\n\n    public int target(int first) {\n        return 2;\n    }\n}\n",
        ),
        (
            "arrow.ts",
            "export const target = ({ first }) =>\n  first + 1;\n",
        ),
        (
            "union.ts",
            "export type target = { kind: 2 }\n  | { kind: 1 };\n",
        ),
        (
            "twins.rs",
            "#[cfg(unix)]\npub fn target() -> u32 {\n    1\n}\n\n#[cfg(windows)]\npub fn target() -> u32 {\n    2\n}\n",
        ),
    ];
    for (name, source) in cases {
        let dir = TempDir::new("layout");
        let hash = |source: &str| {
            dir.write(name, source);
            let node = scan(&dir).get_symbol("target");
            node.unwrap_or_else(|| panic!("{name}: target is not indexed"))
                .hash
        };
        let edited = source.replacen('1', "3", 1);
        assert_ne!(source, edited);
        assert_ne!(hash(source), hash(&edited), "{name}:\n{source}");
        assert_eq!(hash(source), hash(source), "{name}");
    }
}

/// Two functions declared alike with different bodies are different content.
///
/// The same property from the other side, and the shape that found it: two
/// modules each declaring `helper` hashed alike however their bodies differed.
#[test]
fn two_identically_declared_functions_with_different_bodies_hash_differently() {
    let dir = TempDir::new("twins");
    dir.write(
        "twins.rs",
        "mod alpha {\n\
         \x20   pub fn helper() -> bool {\n\
         \x20       true\n\
         \x20   }\n\
         }\n\
         \n\
         mod beta {\n\
         \x20   pub fn helper() -> bool {\n\
         \x20       false\n\
         \x20   }\n\
         }\n",
    );

    let index = scan(&dir);
    let symbols = index.symbol_paths();
    let alpha = symbols
        .iter()
        .find(|s| s.ends_with("::alpha::helper"))
        .expect("alpha::helper");
    let beta = symbols
        .iter()
        .find(|s| s.ends_with("::beta::helper"))
        .expect("beta::helper");

    assert_ne!(
        index.get_symbol(alpha).expect("alpha").hash,
        index.get_symbol(beta).expect("beta").hash,
        "one returns true and the other false, so they are not the same content"
    );
}

/// Tests share the names they reach, so the closures of all of them are walked
/// with one set of answers. A key made from a closure that another test's walk
/// has changed would be stable for the wrong code.
#[test]
fn the_closure_of_a_test_is_the_same_whichever_way_it_is_asked_for() {
    let index = AstIndex::new();
    index
        .scan_directory(Path::new(env!("CARGO_MANIFEST_DIR")))
        .expect("scan this crate");
    let all = index.test_closures();
    assert!(all.len() > 100, "{} tests", all.len());
    for (test, closure) in all.iter().step_by(10) {
        let alone = index.forward_closure(test, AstIndex::CLOSURE_DEPTH);
        assert_eq!(alone.as_ref(), Some(closure), "{test}");
    }
}

/// A Java type is one symbol with all that is in it, and its methods are symbols beside it. A
/// test mentions the type, so its key moves with every method, and the audit looked for the
/// method alone: it reported each test that calls one as skipped by mistake (#164).
#[test]
fn a_key_moves_with_the_method_of_a_type_that_the_test_names() {
    let cases = [
        (
            "Gate.java",
            "package p;\n\npublic class Gate {\n    public static boolean isOpen(int n) {\n        return n > 0;\n    }\n\n    public static class Key {\n        public static int turn() {\n            return 7;\n        }\n    }\n}\n",
            "GateTest.java",
            "package p;\n\nclass GateTest {\n    @Test void opens() { assertTrue(Gate.isOpen(1)); }\n    @Test void turns() { assertEquals(7, Gate.Key.turn()); }\n    @Test void other() {}\n    @Nested class Inner { @Test void nested() { assertTrue(Gate.isOpen(3)); } }\n}\n",
        ),
        (
            "Gate.kt",
            "package p\n\nobject Gate {\n    fun isOpen(n: Int): Boolean {\n        return n > 0\n    }\n\n    object Key {\n        fun turn(): Int {\n            return 7\n        }\n    }\n}\n\nfun beside(): Int {\n    return 5\n}\n",
            "GateTest.kt",
            "package p\n\nclass GateTest {\n    @Test fun opens() { assertTrue(Gate.isOpen(1)) }\n    @Test fun turns() { assertEquals(7, Gate.Key.turn()) }\n    @Test fun other() { beside() }\n    @Nested inner class Inner { @Test fun nested() { assertTrue(Gate.isOpen(3)) } }\n}\n\nclass OnlyTest {\n    @Test fun only() { assertTrue(Gate.isOpen(2)) }\n}\n",
        ),
    ];
    let edits = [
        ("p.Gate::isOpen", "n > 0", "n > 100"),
        ("p.Gate.Key::turn", "7", "8"),
        // Of the file and not of the type: its key only looks as if it were in there.
        ("p.Gate::beside", "return 5", "return 6"),
    ];
    for (name, source, test_name, tests) in cases {
        let dir = TempDir::new("jvm-members");
        dir.write(name, source);
        dir.write(test_name, tests);
        let index = scan(&dir);
        let closures = index.test_closures();
        let tests = tests.matches("@Test").count();
        assert_eq!(closures.len(), tests, "{name}: {closures:?}");
        let audit = index.audit_cache(&EnvironmentKey::uncovered(), 1, 10);
        assert!(audit.agreements > 0, "{name}: {audit:?}");
        // Who names the type is selected for a function beside it as well, by the name that
        // the two have in common. The key is right there and the selector takes one too many.
        let skipped = audit.wrongly_skipped_examples.iter();
        let of_a_type: Vec<_> = skipped.filter(|(of, _)| of != "p.Gate::beside").collect();
        assert!(of_a_type.is_empty(), "{name}: {audit:?}");
        assert!(audit.would_wrongly_skip < 2, "{name}: {audit:?}");

        // What the audit says of a key is what the key does.
        let environment = EnvironmentKey::of(dir.path(), &["javac 21".to_string()]);
        let keys = |index: &AstIndex| -> Vec<Option<String>> {
            let tests = closures.keys();
            tests
                .map(|test| index.closure_hash(test, &environment))
                .collect()
        };
        let before = keys(&index);
        assert!(before.iter().all(Option::is_some), "{name}: {before:?}");
        for (symbol, from, to) in edits {
            if index.get_symbol(symbol).is_none() {
                assert_eq!((name, symbol), ("Gate.java", "p.Gate::beside"));
                continue;
            }
            assert_eq!(source.matches(from).count(), 1, "{name}: {from}");
            dir.write(name, &source.replace(from, to));
            let after = keys(&scan(&dir));
            for ((test, closure), (before, after)) in closures.iter().zip(before.iter().zip(&after))
            {
                assert_eq!(
                    index.key_moves(closure, symbol),
                    before != after,
                    "{name}: {test} and {symbol}"
                );
            }
            dir.write(name, source);
        }
    }
}
