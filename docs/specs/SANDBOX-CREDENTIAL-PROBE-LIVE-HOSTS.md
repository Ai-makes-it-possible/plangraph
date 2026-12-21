# SANDBOX-CREDENTIAL-PROBE-LIVE-HOSTS

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 116972a9a91705cdf2e2b045293ef417e13ab7eb1075b3b682e80b945de56922
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 8e6d50def7de1d2a9b32517cb1a3131fdb084708d567f062fd030c07de4a21f9
- tree SHA-256. 9c9d1b4dbe89fc7efcb198cdd21ef7f9630b947fc3ee7aa9a3a47decece098f5
- evidence_after_deploy. Three sanitized per-host records from the installed release.

## Objective

Record the deployed credential-isolation probe result on each of the three named fleet hosts.

## Decision sources

Run after the parent isolation feature is merged and installed. A binary that is unavailable before installation leaves the live check pending. The base CLI parser at `rust/worker-core/src/bin/pg-host-readiness.rs::run` does not expose this probe.

## State and ownership

The authorized host owner executes the deployed command from the writer identity on the controller, secondary worker and workstation. The probe handles the real configured path inventory. Capture classifications and exit code only, then redact operational paths from the repository report. Keep any exact diagnostic needed for routing in approved host evidence.

## Call paths

On each approved host invoke `pg-host-readiness --credential-probe`, with `--codex` only when selecting the intended installed binary. A config denial with an unreadable control fails B1. Use B2 for approved platform limits.

## Reuse

Use the parent probe and existing configuration inventory in `src/plangraph/config/secret_paths.json`. The older host-readiness spec draft is input. Replace its off-base citations with the current parser anchor and the explicit parent dependency.

## Entry points

- E1. Installed host readiness probe.
- E2. Supported blocked-host observation.

## Tests

The card command asserts the evidence shape. The live observations in Acceptance supply the judged evidence.

## Non-goals

This slice produces live evidence. Product code, deny policies and deploy units are owned by the parent.

## Acceptance

Put one pipe-delimited row per role in the evidence file. Use exactly these nine cells in order: role, status, UTC in second-resolution Z form, full installed revision, exit, config result, control result, limit, and SHA-256 reference to the retained sanitized diagnostic. Use `sha256:` followed by the artifact's 64 lowercase hexadecimal digest. An ISOLATED row requires exit 0, CONFIG-DENIED, CONTROL-READABLE, NONE and a real reference. A BLOCKED row requires exit 1, NOT-PROVEN twice, WSL, APPARMOR or CODEX-PROFILE as the limit, and an approved reference to the exact sanitized diagnostic. Unavailable prerequisites and unrelated failures leave the check pending. The capitalized result tokens are report values. Set CONFIG-DENIED only from the installed probe's config-directory denial and CONTROL-READABLE only from its readable control. Assign NOT-PROVEN only for an allowed BLOCKED result. Match each reference digest to the retained diagnostic and review that observation before accepting the row.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Each approved host has a valid linked probe result or a supported diagnosed platform block. | judged E1: evidence judgment is required for the exact diagnostic / inspect sanitized probe result and validate row fields / three approved host records |
| B2 | E2 | An exit-one row has an allowed platform reason and the exact sanitized diagnostic. | judged E2: platform limits require operator diagnosis / verify WSL AppArmor or old profile capability failure / blocked-host diagnostic |

Run the card's `check_cmd` from the repository root.
