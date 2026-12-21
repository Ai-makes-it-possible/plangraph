# AUTOOS-SKILLS-DELETE-IN-AUTOOS

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 15bafcd111a0dbd8c716e620ef8ee37ac85dfda676e1173ab894b9bd6508b6bd
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- implementation base. AutoOS main at `b778a652`. The card and tree paths below are relative to AutoOS.
- card SHA-256. 463b0d97dc4d716f5c3ba3979edd71b6b80b2280bc6b770d124621d7431ca7af
- tree SHA-256. 873283f52da41870da9be5da774fd2f22fa42a178673a90fd9fd14410d611d14
- evidence_after_deploy. Record AutoOS CI and pre-push evidence, and read back the host relink decision before merge.

## Objective

Remove AutoOS-owned skill copies and the retired runner from the AutoOS repository after the host relink, while retaining AutoOS pre-push trust behavior.

## Decision sources

D-5648 and D-5664 assign skill ownership to plangraph and retire the AutoOS runner, its eleven suites and the ten AutoOS-only skills. D-5668 keeps the repositories independent. D-5692 authorizes the historical unchanged trust-helper relocation and its size-baseline adjustment. That relocation exists on the old AutoOS lane and is not on the inspected AutoOS main. D-6369 changes the relink prerequisite from claim order to merge order. `tools/prepush.py:85` still points to the old trust-helper path on AutoOS main. D-7207 and the current brief supersede the historical permission to change existing Python behavior.

## State and ownership

AutoOS owns its local hook installation and catalog. Plangraph owns the linked skills. Decouple active installer and test discovery first and verify each catalog has no active AutoOS skill component. Keep the old hook implementation available until a separately approved, parity-tested trust-helper relocation or port is ready. The final one delete PR removes the listed tracked skill assets and retired test suites. Preserve project and user data on existing hosts.

## Call paths

Update AGENTS, CLAUDE, GEMINI, README and current help to point to canonical plangraph skill locations. Remove catalog and installed link creation for the retired AutoOS skill components. Check installers and runner discovery in Q1's prerequisite first where a frozen Python caller still depends on the removed tree. Exercise the real AutoOS pre-push hook before the final deletion. Do not add a plangraph runtime dependency to AutoOS's hook.

- E1. AutoOS tracked tree and instructions.
- E2. AutoOS installer discovery.
- E3. AutoOS installed pre-push hook.

## Reuse

Use the old AutoOS decouple lane as a behavior and path reference, especially the relocation baseline and trust tests. On the inspected base `tests/test_prepush_hook.py:35` resolves the trust helper from the old skill directory. Preserve its acceptance coverage in a Rust fixture before retiring that dependency. Existing AutoOS shell and PowerShell entry points remain their own installer adapters.

## Tests

- X1. E1, changed. cargo target skill_retirement::tree_has_no_owned_skill_or_runner. Asserts B1's observable result. File rust/autoos-cleanup-checks/tests/skill_retirement.rs — new.
- X2. E2, changed. cargo target skill_retirement::installer_creates_no_autoos_skill_link. Asserts B2's observable result. File rust/autoos-cleanup-checks/tests/skill_retirement.rs — new.
- X3. E3, changed. cargo target skill_retirement::installed_prepush_preserves_trust. Asserts B3's observable result. File rust/autoos-cleanup-checks/tests/skill_retirement.rs — new.


## Non-goals

Leave vendored source modules whose names contain skills and historical decision text in place. Remove the retired rule entries with the owned skill files. Real host relinking remains a separate step. Never delete a still-live test without a replacement and the necessary ruling.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Inspect staged or committed AutoOS tree and current instructions; fail with the named tracked skill, retired runner, suite or active path still present. | X1 |
| B2 | E2 | Follow the normal installer component resolution for disposable Linux and Windows profiles and assert that no component links an AutoOS skill. | X2 |
| B3 | E3 | Use a disposable Git repository and the installed AutoOS pre-push path to verify it still resolves the trust helper and passes or refuses the preserved fixture cases. | X3 |

Revalidate the write set against current AutoOS main after Q1. Require zero tracked skill assets and no old runner, current instruction grep clean, first-party installer checks, native fixture evidence and green AutoOS CI. Before the one delete PR merges, verify the carry has landed, the host relink is closed per D-6369 and a non-Claude seat has accepted each PR.

Run the card check. Test rows X1, X2, X3 appear in the card command and tree.

## Questions

- Q1. Which authorized prerequisite delivers trust-helper and frozen caller parity? Default: use a separately scoped Rust migration for the hook and any remaining active frozen callers, then rebase the delete card on the accepted AutoOS head. Option B: ask the owner to confirm that the byte-for-byte historical move is still authorized under the freeze and handle its callers separately. Do not dispatch the delete card until either route is verified.

- Q2. How should the driver record the scrub finding for the tracked, date-stamped AutoOS proposal filename? Default: retain its exact deletion scope and obtain a value-scoped disposition through the existing scrub review process. Option B: approve an AutoOS-only scope annex where that file can be named and checked directly.
