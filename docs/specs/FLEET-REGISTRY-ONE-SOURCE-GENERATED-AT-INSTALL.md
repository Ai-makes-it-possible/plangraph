# FLEET-REGISTRY-ONE-SOURCE-GENERATED-AT-INSTALL

- plan_source. `plangraph:FLEET-REGISTRY-ONE-SOURCE-GENERATED-AT-INSTALL`, D-6962, D-6965, D-7009. SHA-256 0aa38f69334888caa9d831fa2211d41fdaf8666542f2a9accdd85dc66536c87e (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 53de52402fead998daa1031d7f9f340d64c3e13d14fb3462943a2fe73a31871a
- tree SHA-256. 298bee283d94408b12006c25ae56c6db1ba81832d7b7abd839d1c5342fbf1485
- evidence_after_deploy. `plangraph genconfig digest`, run once on the keeper host, on the second Linux writer host and on a Linux writer inside Windows, prints the same SHA-256 three times.

## Dispatch prerequisites

- Held at dispatch false

## Objective

One registry file lists every host. The release install and each host-sync timer cycle write `~/.config/plangraph/hosts.json` from it, with `self` set to this computer. A file that was changed by hand is reported, kept as a copy and replaced.

Already on `main`: the log line of a failed projection names the rejected field and value (`host_projection.rs`, `ProjectionError`; `host_sync_release/projections.rs:19`), and `genconfig` derives `ps-hosts.json` and `overflow-hosts.json`.

## Decision sources

- Decided: the registry file lies in the private data repository, not in this one, because this repository holds no host name or address (`AGENTS.md`). The new site key `paths.hosts_source` names it (`~/` expands). Without the key nothing changes on a computer.
- Decided: the source has the form of `hosts.json`; its `self` is ignored and may be left out. The generated file is the source with `self` set to the id of the matching entry. Entries are copied unchanged, keys sorted.
- Decided: this computer's name is `PLANGRAPH_HOST_NAME`, else the kernel host name, else `COMPUTERNAME`. It matches an id or alias without regard to case, first whole, then up to the first dot.
- Decided: the generated file must pass `HostRegistry::from_json_str`. A missing or invalid source, or no matching entry, changes no file, prints `FAIL host registry source PATH: REASON` with the field, host id or name tried, and lets the release and the cycle go on with the current file.
- Decided: when the current `hosts.json` differs from the generated one as JSON, the step prints `hosts.json differs from PATH: IDS` (ids changed, added or removed, never values), saves the old bytes as `hosts.json.replaced` and writes the new file with mode 0600. A missing `hosts.json` is written. `host-sync run --dry-run` prints the line and writes nothing.
- Decided: the entry named by `self` gets no route in `ps-hosts.json` or `overflow-hosts.json`, so a shared registry never sends a computer to itself. Its public repository paths stay.
- Decided: every computer gets every entry. A route it cannot reach fails its probe and gets no work.
- Decided: the first source is made in a live step from the keeper host's file, plus the hosts only other files name. A machine listed under two names keeps the keeper host's id; the other name becomes an alias. Where caps or floors differ, the keeper host's value stands.

## State and ownership

- The source in the data repository is the record; `hosts.json` is generated output. How the data checkout is updated does not change.
- `host_registry_source` (new, `pg-worker-core`) owns rendering, comparison and digest. `projections::refresh` stays the one place that writes during install, restore and the timer cycle.

## Call paths

- E1. Release install and restore call `projections::refresh(home)`: read the site key, render, compare, write, then project as today. With the key set it also runs when `hosts.json` is missing.
- E2. `host-sync run` calls the same function before it reads the rollout config.
- E3. `plangraph genconfig digest [--registry FILE]` prints the SHA-256 of the registry without `self`, keys sorted, and the number of hosts.
- E4. `host_projection::generate` leaves out the routes of the `self` entry.

## Reuse

- `hosts::HostRegistry` (validation, `resolve`, `same_name`), `host_projection::{read_file, sync, config_dir}`, `run::record_io::atomic_write_private`, `site::config::{SiteConfig::load, expand}`.

## Non-goals

- Changing the fields of the registry, the schema or the floors.
- Creating tokens or SSH keys for a host.
- Pulling the data repository.
- Removing `PG_DATA_DIR` or the data checkout lookup through `hosts.json`.

## Documents

`docs/site-config.md` and `examples/site.toml.example` get the key. `skills/host-setup/SKILL.md` phase 12 and `references/register.md` R3 say: with the key set, add the host to the source file, not to `hosts.json`.

## Tests

All fail today: the module, the digest operation and the site key do not exist, and `self` gets a route.

- X1. E1, changed. cargo target pg-worker-core::host_registry_source::tests::three_host_names_get_the_same_ids_and_differ_only_in_self. Asserts B1's files.
- X2. E1, changed. cargo target plangraph-cli::host_sync::release::projections::tests::a_hand_edited_file_is_reported_kept_and_replaced. Asserts B2's line, copy and new file.
- X3. E1, changed. cargo target plangraph-cli::host_sync::release::projections::tests::a_bad_source_or_unknown_name_keeps_the_file_and_names_the_cause. Asserts B3's rule.
- X4. E2, changed. cargo target plangraph-cli::host_registry_source::the_timer_cycle_writes_from_the_source_and_a_dry_run_does_not. Asserts B4's two runs of the installed command with a temporary home.
- X5. E3, changed. cargo target plangraph-cli::genconfig::the_digest_command_ignores_self_and_key_order. Asserts B5's equal and unequal digests and the number of hosts in the output of `plangraph genconfig digest --registry FILE`.
- X6. E4, changed. cargo target pg-worker-core::host_projection::tests::the_own_entry_gets_no_route. Asserts B6's routes.

## Acceptance

Commands: `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib -- host_registry_source host_projection`, `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- host_sync::release::projections` and `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test host_registry_source`; for X5 `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test genconfig`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Three host names give the same host ids and files that differ only in self. | X1 |
| B2 | E1 | A hand-edited file is reported, kept as a copy and replaced. | X2 |
| B3 | E1 | A bad source or unknown name changes nothing and is named. | X3 |
| B4 | E2 | The timer cycle writes the file; a dry run does not. | X4 |
| B5 | E3 | The digest is equal for files that differ only in self. | X5 |
| B6 | E4 | A computer has no route to itself. | X6 |
| B7 | E3 | Three computers print the same digest. | judged: needs the live computers and the source in the data repository / three equal lines / `plangraph genconfig digest` on each |
