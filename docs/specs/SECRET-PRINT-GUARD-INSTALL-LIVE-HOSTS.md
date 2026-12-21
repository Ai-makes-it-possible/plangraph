# SECRET-PRINT-GUARD-INSTALL-LIVE-HOSTS

- plan_source. Supplied keeper contract for `plangraph:SECRET-PRINT-GUARD-INSTALL-LIVE-HOSTS`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `0f0316708ad5a0c2c472ebacc231ca0246008029bbf22c181f8c4b4f0f4b055c`.
- tree SHA-256. `d139f1b7754f80ec26e4bc83cff04635b69e79a4299638a8034ade5e99f9efb8`.
- evidence_after_deploy. Three fixture-only fleet results with installed revision and routing approvals.

## Objective

Install the merged session guard through the approved fleet settings and record fixture denial and metadata controls on each host.

## Decision sources

Use the supplied Live clause of LE-WRITER-SESSION-PRINTED-CLIENT-KEY-BY-CAT-OF-CONFIG-DIR. The base has `pg-hook secret-read` and project-local settings described at `docs/rust-hooks.md:314`. Fleet registration requires the host-specific routing D-id and the installed release.

## State and ownership

The approved host settings owner backs up the active fleet configuration, installs the binary and checks the registered hook from the actual fleet session. If readback fails, restore the captured settings. Keep fixture content and operational settings out of the repository evidence.

## Call paths

Use `tools/hooks/install_hooks.sh --session-rust` and the fail-closed command pattern documented at `tools/hooks/install_hooks.sh:51`. Register blocking `PreToolUse` with matcher `Bash|Read|Grep` in the settings used by fleet sessions. Open a fresh session with fixture roots and run E1. Probe B1 against disposable settings.

## Reuse

Use the existing Rust guard command and the fixture CLI pattern in `rust/pg-hook/tests/secret_read.rs`. Reuse the earlier draft's report format and check the landed installer and project registration at the current base.

## Tests

The acceptance observations below run against the requested evidence source.

- E1. Run an approved fleet session with fixture-only home and configuration roots. Confirm `secret-read: refused` for the fixture print attempt and success for `ls`, `stat` and `wc -c`.
- B1. Verify the installed binary and registration readback. In isolated fixture settings check that the guarded command fails closed when its binary is absent.

## Non-goals

Keep the transcript watchdog and project hook implementation in their own lanes. Host settings are external to this repository write set.

## Acceptance

Require one `PASS` row per role with UTC, installed revision, routing D-id, guard refusal and metadata results, plus B1 readback. The card command checks the report. Closure needs all three live passes.

Run `awk -F '|' '/^\| (controller|worker|workstation) \| PASS \|/ { if (seen[$2]++ || NF < 9 || $0 ~ /\|[[:space:]]*\|/) bad=1; n++ } END { exit !(n==3 && !bad) }' docs/evidence/SECRET-PRINT-GUARD-INSTALL-LIVE-HOSTS.md`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. Which settings file does each fleet launcher actually load? Default. Use the existing active settings discovered by readback and name each authorized target in the routing record. Option. Approve a dedicated shared fleet settings source and explicitly bind it to the launcher.
