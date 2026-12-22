# SECRET-PRINT-GUARD-INSTALL-LIVE-HOSTS

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 e79d99e4d1ce7a8337a3a66ac6b4a057abf365303e279c2c68ec550652029502
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. b546709021f3cdf9f3a53417fec33d7825b95f976c7dc33767f56ba2975c73bd
- tree SHA-256. 6a2b399f44ac04070896243724c7e27e45b33468f2b2f60a02f45d71eea88c7a
- evidence_after_deploy. Three fixture-only fleet results with installed revision and routing approvals.

## Objective

Install the merged session guard through the approved fleet settings and record fixture denial and metadata controls on each host.

## Decision sources

Use the supplied Live clause of LE-WRITER-SESSION-PRINTED-CLIENT-KEY-BY-CAT-OF-CONFIG-DIR. The base has `pg-hook secret-read` and project-local settings described at `docs/rust-hooks.md:314`. Fleet registration requires the host-specific routing D-id and the installed release.

## State and ownership

The approved host settings owner backs up the active fleet configuration, installs the binary and checks the registered hook from the actual fleet session. If readback fails, restore the captured settings. Keep fixture content and operational settings out of the repository evidence.

## Call paths

Use `tools/hooks/install_hooks.sh --session-rust` and the fail-closed command pattern at `tools/hooks/install_hooks.sh:51`. Register blocking PreToolUse with matcher Bash, Read and Grep in the effective fleet settings. Run E1 in a fresh fixture-only session. Exercise the E2 missing-binary condition against disposable settings.

## Reuse

Use the existing Rust guard command and the fixture CLI pattern in `rust/pg-hook/tests/secret_read.rs`. Reuse the earlier draft's report format and check the landed installer and project registration at the current base.

## Entry points

- E1. Approved fleet session hook check.
- E2. Blocking registration readback.

## Tests

The card command asserts the evidence shape. The live observations in Acceptance supply the judged evidence.

## Non-goals

Keep the transcript watchdog and project hook implementation in their own lanes. Host settings are external to this repository write set.

## Acceptance

Use a single pipe-delimited table with eight data cells per role: role, PASS, UTC in second-resolution Z form, full installed revision, routing D-id, refusal, metadata and blocking readback. Use refusal beginning `secret-read: refused`, metadata `LS=0 STAT=0 WC=0` and readback `HOOK-VERIFIED MISSING-BINARY-BLOCKED`. Put both registration and missing-binary outcomes in the combined blocking-readback cell of each role row. Every role verdict row is checked, including failures and duplicates. Each field must reflect the actual fixture run and settings readback.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | All three roles recorded a refusal, three passing controls and a fail-closed missing-binary readback. | judged E1: live registration requires readback / verify the three metadata controls per role and use B2 for blocking readback / approved fixture and settings records |
| B2 | E2 | Each PASS row includes missing-binary refusal and verified active hook settings. | judged E2: registration needs host readback / compare installed entry to fixture result / exact per-role readback |

Run the card's `check_cmd` from the repository root.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. Which settings file does each fleet launcher actually load? Default. Use the existing active settings discovered by readback and name each authorized target in the routing record. Option. Approve a dedicated shared fleet settings source and explicitly bind it to the launcher.
