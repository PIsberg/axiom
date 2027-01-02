# Axiom Autonomous Agent Guidelines

When interacting with a codebase equipped with the Axiom engine, ALWAYS follow the agent-native loop over MCP stdio rather than legacy whole-repo scans:

1. **Symbol Navigation (`axiom_query_symbol`)**:
   - Query exact AST symbol metadata, declarations, and dependency graphs before modifying code.
   - Use short names or fully-qualified paths.
   - Answers follow edits, so there is no need to scan again after one. If an answer has an `index_stale` field, it is from before the files it names changed: do not rely on it for those.

2. **Predictive Test Selection (`axiom_get_blast_radius`)**:
   - Before running test suites, query `axiom_get_blast_radius` on target symbols.
   - While you work, run the tests in `impacted_tests` (typically 80-99% pruned).
   - A test that `impacted_tests` does not name can still fail. Before the change is finished, call `axiom_affected_tests` with `since` set to the branch it goes to, and run all of its `commands`. When it says `run_everything`, that is the whole suite. For Java, a run of `axiom record` makes that answer shorter: see the `axiom-engine` skill.

3. **Sub-Second Sandbox Validation (`axiom_eval_patch`)**:
   - Validate logic hypotheses and test snippets in the native multi-language sandbox.
   - Supports Java (JUnit/asserts), Rust, Python, TypeScript/JavaScript, Go, Scala, Kotlin, and WASM.

4. **Targeted Test Execution (`axiom_run_tests`)**:
   - Run test commands targeted to the impacted tests to capture real execution verification.

   - In a Java project that Maven builds, call `axiom_quick_tests` after each edit first: it compiles only what changed and answers in seconds. `GREEN_SO_FAR` is a reason to go on and no result: run its `confirm_with` by `axiom_run_tests` before you say that something works.

5. **Atomic Multi-Agent Mutation (`axiom_apply_mutation`)**:
   - Apply Tree-CRDT atomic symbol updates to prevent textual diff conflicts in multi-agent swarms.
   - Set `write_source` to change the file as well. `edit` replaces a symbol, adds one after it (`insert_after`) or deletes it. What other agents wrote there meanwhile is kept, or the answer is `CONFLICT` and the file is as it was.

6. **Cryptographic Attestation (`axiom_attest_commit`)**:
   - Seal verified changes with prompt, symbol, and execution verification in the tamper-evident Merkle ledger.
