# axiom-proto

Wire types only: `AstNode`, `CtopReport`, `ProvenanceAttestation`. The leaf of the dependency
graph; nothing here may depend on another axiom crate.

## The seal covers every stored field, and it did not always

`digest_for` hashes every stored field but `seal` and `signature`, each length-prefixed, for the seal
and again under another context for the signature. It takes the record apart by name with no `..`, so a
field added to `ProvenanceAttestation` does not compile until somebody decides whether it is covered,
and one that is not covered is forgeable. `tests/seal_covers_the_record.rs` edits every field the
record serialises, one at a time, and reads that list off the record.

The seal has been too narrow twice. It once left out `verified_by`, so editing `reported` to `sandbox`
in an unsigned ledger left a record that printed VALID, which forges the whole distinction the record
exists to carry. Then `prompt_digest` and `sandbox_trace_hash` were outside it and unchecked (#80),
and `prompt_digest` is published in the SLSA statement.

The signer's `public_key` is inside the seal, which is why `sign_with` seals again. Outside it, taking
the signature and the key off a record made it an unsigned one that nothing could be said against.

## A record can be checked without its prompt, except an old one

The seal was over the prompt until 2026-12-24, and the ledger does not hold prompts (#110). So the
dashboard could not check a seal, `axiom verify` could not tell an edited record from a wrong prompt,
and `git-hook --trusted-key` reported "Verified signatures" having compared public keys, which anybody
can copy. Now the seal is over `prompt_digest`, the whole digest and not half of one, and `state()`
answers from the record alone: `Intact`, `Altered` or `NeedsPrompt`.

`NeedsPrompt` is the first format, told by a seal without `v2` in it. `verify_first_format` and
`signing::first_format` have to go on accepting those: a ledger is append-only and nobody can seal its
old records again. `tests/fixtures/ledger_v1.jsonl` was written by the last axiom that made them, so do
not regenerate it.

**`NeedsPrompt` is not a pass.** Anybody can edit a record and give it a seal of the first format, which
its own fields cannot contradict. The next record's `previous_seal` does, but the last record has
none, and the fields of one that was old all along say nothing either. So `git-hook` with `--strict` or
`--trusted-key` fails on such a record, and `--slsa` leaves it out. A new caller of `state()` has to say
what it does with that answer.
