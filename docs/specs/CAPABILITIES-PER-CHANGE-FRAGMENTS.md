# CAPABILITIES-PER-CHANGE-FRAGMENTS

- plan_source. Supplied keeper digest for `plangraph:CAPABILITIES-PER-CHANGE-FRAGMENTS`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `1edd6ae814eab3f2028bbfd4bfb2185b88e61ff45a5f0fa26c760c8439a28133`.
- tree SHA-256. `e559b23df124f99a4a5f221c2af3c8fd70191558527e18fd41aff3c7ceb82053`.
- evidence_after_deploy. Record a gate pass on the migrated base declarations plus two independently added fragments, and refusals for cross-file duplicates.

## Objective

Load the base capability declarations and per-item fragments as one collision-checked registry.

## Decision sources

The digest names B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES as the owner of capability validation. At the pinned base, `capabilities.toml:1` declares quoted-command tables with documentation fields. Take the reader prerequisite from PR #1386 at `335e22d94391afd7de5b559322d27bcafba3a7d0`, specifically `rust/plangraph-cli/src/capabilities.rs::{Map,Capability}`, its discovery module, and `tests/capabilities.rs` in the same crate. Sequence the fragment change after that reader and its CI wiring. The tree marks the reader and test as changed relative to this pinned prerequisite, and the main base is still the repository fact baseline.

## State and ownership

Use one TOML schema. The base registry and each fragment use `[[capability]]` rows with the prerequisite's `name`, `summary`, `doc`, `owner`, `language`, `status`, `entry_points`, `twins` and `retired` fields. Keep `[mcp_tools]` in the base file. Reconcile the existing quoted-command documentation declarations once in `capabilities.toml`: preserve each documented command as the corresponding canonical discovered entry-point ID and resolve its documentation target and owner against the prerequisite map. Amend an existing owner row when it already covers that command. Add a row for an uncovered live capability using source ownership and documentation verified in the checkout. Record explicit dispositions for genuinely retired declarations. The final reader accepts only the `Map` schema.

A change declaring a capability adds `capabilities.d/<ITEM>.toml` named by its keeper item ID. Read the base first and regular direct-child TOML fragments in lexical order. An absent directory is an empty fragment set. Refuse unreadable, malformed, symlinked or incorrectly named inputs and any fragment-level `mcp_tools` table. Reject repeated capability names and repeated canonical entry-point IDs across files even when values match. Diagnostics name the duplicate identity and both relative paths.

## Call paths

Extend the B9A gate's single load for all existing coverage checks and its CI invocation. Reuse its parsed map and carry declaration provenance through validation. Teach the per-item authoring rule in `AGENTS.md`. D-7207 applies to gate and fixture code. Choose the keeper's per-item layout over the per-binary implementation at PR #1489 head `414d2916ab5b`. Use that lane as reference for conflict evidence and coordinate its replacement if still open. The implementation starts from the pinned reader prerequisite.

## Reuse

Keep the B9A schema, obligation detection and command coverage. Use the same TOML parser for the base and every fragment.

## Tests

Drive the gate with a base-only checkout and with two fragments. `loads_independent_fragments_together` covers a command declared only in each fragment. `duplicate_command_names_both_paths` exercises base/fragment and fragment/fragment duplicates for both capability identity and entry-point identity. `refuses_malformed_or_unreadable_fragment` exercises malformed fragments and a fragment containing `mcp_tools`. `migrated_base_declarations_preserve_entry_point_coverage` compares the migrated registration with the documented commands from the bound base, including matched aliases and recorded retired commands.

## Non-goals

Changing public-command discovery, a second registry reader, or a compatibility parser for the quoted-command schema.

## Acceptance

Run the card check with the dependency integrated. Fixtures must pass with two distinct owner items and fail when they declare the same command. Verify that gate discovery has one registry reader.
