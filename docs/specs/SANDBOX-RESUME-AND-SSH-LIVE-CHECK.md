# SANDBOX-RESUME-AND-SSH-LIVE-CHECK

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 7a443199f79e0ecbc3b917db670d986f1a86f85cd2a55ab1d5524f60c506a4c3
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. b27a82115b8f05b8b841b0e83ba5bca4497eef2932b72fc15e3b1de8fdb037e9
- tree SHA-256. 89fb275720dfdef5b56a0e9321401003f465035b4c2c9353a5bf3846d8869132
- evidence_after_deploy. One authorized canary row with paired run identities, installed revision, fixture denial and the SSH fetch result.

## Objective

Prove that one genuinely resumed native writer preserves fixture path denial and SSH fetch.

## Decision sources

The parent isolation release must be installed on the canary. `rust/pg-spawnd/tests/native_resume_route.rs::resumes_same_session_and_produces_new_commit` provides the same-session reference. The supplied incident shows a disk-low run can lack the complete native writer record required to resume.

## State and ownership

Use a disposable fixture config root and approved SSH checkout. Retain origin and resumed run correlation, same-session proof, installed release and sanitized outcome. Remove fixture state after capturing it. If the selected run is not resumable, keep the refused result and choose a healthy native run for a new canary pair.

## Call paths

Start an ordinary native writer and complete one turn. Resume that run via `pg-spawnd resume` with its `--prompt-file`. The resumed fixture checks a harmless file under its config root and fetches via SSH from the approved remote. Verify SSH host checks stay enabled. If known-hosts access is the specific failure, record it and resolve Q1 before selecting any policy edit.

## Reuse

Use the native resume route described in `docs/native-codex-writer.md` and the installed profile. The older host-readiness draft is reused for the evidence format. Compare the identity saved by the start with the actual resumed identity.

## Entry points

- E1. Resumed native session.
- E2. Resume identity and SSH diagnostic.

## Tests

The card command asserts the evidence shape. The live observations in Acceptance supply the judged evidence.

## Non-goals

The report is the writable deliverable. A profile modification needs its own approved scope and retest. The fleet operator settings decision belongs to their owner under Q2.

## Acceptance

Write one pipe-delimited canary row with ten data cells in order: canary, DENIED, FETCH-OK, UTC in second-resolution Z form, full installed revision, original session digest, resumed session digest, read result exit, fetch exit and sanitized evidence digest. Represent each digest as `sha256:` followed by 64 lowercase hexadecimal digits. Compute each session digest independently from the exact UTF-8 `session_id` in its owner run record, with no trimming or appended newline. Refuse empty or placeholder source identities. The native fixture at `rust/pg-spawnd/tests/native_resume_route.rs:121` illustrates the source field. Retain both source records and resume linkage in authorized evidence. Verify the evidence digest against the retained sanitized proof and recompute the session digests before accepting the card's equality check. The fixture read exits 1 and the SSH fetch exits 0. Any different result or a second canary verdict row fails. Record both observations even when the canary does not pass.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Matching session proof, denied fixture read and validated SSH fetch are recorded. | judged E1: session identity requires transcript comparison / recompute both session digests from the authoritative records and verify both exits / same-session proof and canary row |
| B2 | E2 | An unpaired or failed run is recorded and cannot supply a passing row. | judged E2: diagnostic attribution requires session records / keep both outcomes for routing / original and resumed records |

Run the card's `check_cmd` from the repository root.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. If known-hosts access alone blocks SSH, which policy correction is approved? Default. Route a separate verified private-key-only deny change and retest both protections. Option. Retain directory denial and use an approved host-key location outside the denied tree.

- Q2. Do the fleet operator sessions need their own isolation profile? Default. Retain the current operator session policy pending a scoped owner decision. Option. Approve a dedicated profile and a separate regression check.
