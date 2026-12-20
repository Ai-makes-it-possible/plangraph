# CAPABILITIES-PER-CHANGE-FRAGMENTS

- plan_source. Supplied keeper digest for `plangraph:CAPABILITIES-PER-CHANGE-FRAGMENTS`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `fec231e26adbaf0fb10dfcbf15f0f080aea6309a8fbd0e93ca0b53f9248dd87c`.
- tree SHA-256. `335b138734d332965beae39a576fc6327cf54b248004ea88b9dc5704bd1f3b53`.
- evidence_after_deploy. Record a gate pass on the unchanged base declarations plus two independently added fragments, and a refused fixture with a cross-file duplicate.

## Objective

Load the base capability declarations and per-item fragments as one collision-checked registry.

## Decision sources

The digest names B9A-CAPABILITY-GATE-AND-DECISIVE-DUPLICATES as the owner of capability validation. The pinned tree has declarations keyed by quoted public command in `capabilities.toml:1`. Open PR #1386 supplies the Rust reader in `rust/plangraph-cli/src/capabilities.rs`, discovery in `capabilities_discover.rs`, and a CI gate. These are prerequisite interfaces outside the bound base. Start the fragment delta once the reader is present and use its actual entry point and fixture.

## State and ownership

The tracked base file retains its declarations. A change that declares a public command adds `capabilities.d/<ITEM>.toml` using the same table and field schema. Read the base first, then regular direct-child TOML fragments in lexical order. Treat an absent directory as an empty fragment set. Propagate unreadable or malformed input, and reject duplicate command keys across files even if their values match. The error names the key and both relative paths. Refuse invalid fragment names and symlinked fragment inputs. The gate reads the tree and owns no persistent state.

## Call paths

Extend the B9A gate's single load for all existing coverage checks and its CI invocation. Reuse its parsed map and carry declaration provenance until validation completes. Teach the authoring rule in `AGENTS.md`. D-7207 applies to all gate and fixture code. PR #1489's per-binary layout differs from the keeper digest's per-item layout. Obtain a disposition through D-7249's decision authority if that layout lands first, and bind the resulting rule in the card before starting.

## Reuse

Keep the B9A schema, obligation detection and command coverage. Use the same TOML parser for the base and every fragment.

## Tests

Drive the gate with a base-only checkout and with two fragments. `loads_independent_fragments_together` must cover a command declared only in each fragment. `duplicate_command_names_both_paths` checks base/fragment and fragment/fragment duplicates in stable order. `refuses_malformed_or_unreadable_fragment` proves a bad file fails the gate, and `existing_base_declarations_still_pass` protects compatibility.

## Non-goals

Migration of existing tables, changing detection of public commands or permitting duplicate keys.

## Acceptance

Run the card check with the dependency integrated. Fixtures must pass with two distinct owner items and fail when they declare the same command. Verify that gate discovery has one registry reader.
