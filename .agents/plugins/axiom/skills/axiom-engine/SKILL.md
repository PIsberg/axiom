---
name: axiom-engine
description: >-
  Agent-native software engineering workflow using the Axiom Merkle AST CAS,
  topological blast radius test pruning, sub-second multi-language sandbox evaluation,
  Tree-CRDT multi-agent mutation, and cryptographic provenance attestation.
---

# Axiom Engine Skill

Use this skill when developing, refactoring, evaluating, or testing code in a workspace indexed by Axiom.

## Autonomous Workflow Loop

### 1. Query Symbol Metadata
Before making edits, look up symbol dependencies, exact signatures, and hashes:
```json
{
  "name": "axiom_query_symbol",
  "arguments": {
    "symbol_path": "com.example.service.OrderService::processOrder"
  }
}
```

Answers follow edits, so there is no need to scan again after one. If any answer has an `index_stale` field, it is from before the files it names changed: do not rely on it for those.

### 2. Compute Predictive Blast Radius
Determine which test suites are impacted by changes to the symbol:
```json
{
  "name": "axiom_get_blast_radius",
  "arguments": {
    "symbol_path": "com.example.service.OrderService::processOrder",
    "max_depth": 1
  }
}
```
Run `impacted_tests` while you work instead of the full suite. It says what to run first, not what may be left out: a test it does not name can still fail.

Before the change is finished, ask for every test that the whole diff can make fail:
```json
{
  "name": "axiom_affected_tests",
  "arguments": {
    "since": "main"
  }
}
```
Run each of its `commands` with `axiom_run_tests`. `run_everything` means that the change could not be followed, and then they run the whole suite. Write a test for what `changed_and_untested` lists, or say that it has none. In a Java project where the answer names most of the suite, `axiom record --test-command "<the project's test command>"` keeps what each test ran, and later answers leave out the tests that did not run a changed method. It takes one full run with everything committed, so ask before you start it.

### 3. Evaluate Hypotheses in Sandbox
Run rapid validation snippets across Java, Rust, Python, Go, TypeScript/JavaScript, Kotlin, and Scala:
```json
{
  "name": "axiom_eval_patch",
  "arguments": {
    "symbol_path": "com.example.service.OrderService",
    "code_snippet": "import com.example.service.OrderService;\npublic class AxiomEval {\n    public static void main(String[] args) {\n        OrderService svc = new OrderService();\n        assert svc.processOrder(100);\n    }\n}"
  }
}
```

### 4. Run Targeted Project Tests
In a Java project that Maven builds, get a first answer after each edit without the build:
```json
{
  "name": "axiom_quick_tests",
  "arguments": {
    "tests": ["OrderServiceTest"]
  }
}
```
Without `tests` it takes those that the change can make fail. The first call runs the build, to learn from it. `RED` has the failures. `GREEN_SO_FAR` is a reason to go on and no result: nothing is recorded, and `not_checked` names checks of the build that did not run. Run `confirm_with` by `axiom_run_tests` when you think that you are done.

Execute project test runners (e.g. Maven, Gradle, Cargo, Pytest) for impacted tests:
```json
{
  "name": "axiom_run_tests",
  "arguments": {
    "command": "mvn test -Dtest=OrderServiceTest#testProcessOrder"
  }
}
```

`NO_TESTS_RAN` means the filter matched nothing: fix it before going on. Pass the `task_id` that comes back to the next step.

### 5. Attest Verified Changes
Record tamper-evident Ed25519-signed provenance in the ledger:
```json
{
  "name": "axiom_attest_commit",
  "arguments": {
    "prompt": "Implement validated order discount logic",
    "symbol_path": "com.example.service.OrderService::processOrder",
    "ctop_task_id": "test_run_12345",
    "agent_identity": "antigravity-pair-programmer"
  }
}
```
