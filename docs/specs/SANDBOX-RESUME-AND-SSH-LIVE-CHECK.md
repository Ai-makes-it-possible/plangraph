# SANDBOX-RESUME-AND-SSH-LIVE-CHECK

- plan_source. Supplied keeper contract for `plangraph:SANDBOX-RESUME-AND-SSH-LIVE-CHECK`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `9cbf15dc562062edaa9b89592770f0eda54464df50aa4a7b9d191313efe76441`.
- tree SHA-256. `19368945274d5ed4b91ff41a164de58faf101f7fa0a39aa88525d7aca0103f39`.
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

## Tests

The acceptance observations below run against the requested evidence source.

- E1. Verify that a healthy native writer finishes a turn, then resumes with the original session identity. In that resumed context, record the fixture read denial and an authenticated, host-verified SSH fetch against the approved remote.
- B1. If the resume is refused or SSH fails, record sanitized diagnostics. A fresh session or a fetch outside the resumed writer cannot pass E1.

## Non-goals

The report is the writable deliverable. A profile modification needs its own approved scope and retest. The fleet operator settings decision belongs to their owner under Q2.

## Acceptance

Record both observations whether the check passes or fails. Emit one canary row with `DENIED` and `FETCH-OK` only with matching session proof, installed revision, UTC and exit results. The card command checks the report row. Close only with E1 and a real SSH fetch from the resumed writer.

Run `awk -F '|' '/^\| canary \| DENIED \| FETCH-OK \|/ { if (NF < 8 || $0 ~ /\|[[:space:]]*\|/) bad=1; n++ } END { exit !(n==1 && !bad) }' docs/evidence/SANDBOX-RESUME-AND-SSH-LIVE-CHECK.md`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. If known-hosts access alone blocks SSH, which policy correction is approved? Default. Route a separate verified private-key-only deny change and retest both protections. Option. Retain directory denial and use an approved host-key location outside the denied tree.

- Q2. Do the fleet operator sessions need their own isolation profile? Default. Retain the current operator session policy pending a scoped owner decision. Option. Approve a dedicated profile and a separate regression check.
