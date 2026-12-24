# KEEPER-SNAPSHOT-EMPTY-PROJECTION

- plan_source. keeper item plangraph:KEEPER-SNAPSHOT-EMPTY-PROJECTION (review of KEEPER-SNAP-S1-FILTERS, PR 529). Source digest SHA-256 006a2d9d45123523acc5243bdd219d0f452e76a169b620e756bf41579c306d36 (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. e6de8cb48c0d27eba5c7a9759c7e5530efa5638653802712abe663151f067bb6
- tree SHA-256. c5051e23729e066984dc43b7900e642d91569d5437bdead00ecdcbf7d697b2d0
- evidence_after_deploy. After host sync and a Keeper restart, `GET /v1/snapshot?fields=&blocks=items` answers items that hold only `key`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A sent but empty `fields` returns key-only items and a `filter` echo, over HTTP and from the Keeper's store call.

## Decision sources

- Premise holds: `src/plangraph/keeper/snapshot_filter.py:47` drops a blank value; `src/plangraph/keeper/api.py:124` parses the query without blank values; `refresh_preview/python/snapshot_cache/views.rs` `selectors` skips blank values too.
- Decided: only `fields` changes. Blank `open`, `closed`, `since`, `blocks` and `fmt` stay omitted.
- Decided: over HTTP, `fields` is empty when the parameter is sent and every value of it is blank. One non-blank value wins as today.
- Decided: all new behaviour is Rust bound into the daemon. No Python line is added. The store without the daemon keeps the old behaviour; only the daemon serves the Keeper.
- Decided: a filtered HTTP snapshot exists only with the committed-read cache (PostgreSQL). The other path ignores every filter today and stays so.

## State and ownership

No stored state. The full snapshot and published snapshot files are byte-identical to before.

## Call paths

- E1. HTTP: `snapshot_cache.rs::read` -> `views::selectors`. Parse the raw query of `handler.path` with `urllib.parse.parse_qs(..., keep_blank_values=True)` through the bridge; for an empty `fields`, put `fields = ""` into the filters before they are validated. Cached shaping in `projection.rs` then keeps `key` alone.
- E2. Store call: `Store.snapshot(fields="")` -> `_snapshot` -> `snapshot_filter.build` -> `_validate`. `bind_snapshot_cache` replaces the module's `_validate` with a native wrapper that calls the original and sets `values["fields"] = []` when `params["fields"] == ""`. The reply then passes through `deployment/read.rs::snapshot`, where `projected` must mean "`fields` is not null". Today an empty list is falsy and would add `effective_state`, `deployment` and `depends_on_deployed` to key-only items.

## Reuse

The S1 validator and both shapers. The fixture of `tests/keeper_snapshot_cache` with `f.get` and `f.uncached`.

## Tests

Both cases are in `rust/plangraph-cli/tests/keeper_snapshot_cache/protocol.rs`, need PostgreSQL and skip without `PLANGRAPH_TEST_PG_DSN`. Run them through `plangraph host-sync --run-writer-test-postgres`.

- X1. E1, changed. cargo target keeper_storage_schema::keeper_snapshot_cache::protocol::keeper_snapshot_cache_serves_an_explicit_empty_projection. Asserts B1's reply: `snapshot?fields=` and `snapshot?open=1&fields=` hold items with exactly `key`, `filter.fields == []` and `returned == total`; `fields=&fields=title` selects `title`; `fields=&fmt=text` is refused as `fmt`; `snapshot?open=&closed=&since=&blocks=&fmt=` equals the full bytes. Fails on the base.
- X2. E2, changed. cargo target keeper_storage_schema::keeper_snapshot_cache::protocol::keeper_snapshot_cache_keeps_the_store_call_and_http_equal_for_an_empty_projection. Asserts B2's equality: `f.uncached("snapshot", {"fields": ""})` equals the HTTP body of `snapshot?fields=`, with no added deployment field; with `""` for `open`, `closed`, `since` and `blocks` it equals the full snapshot. Fails on the base.

`tests/test_snapshot_filter.py::test_blank_omitted` pins the old rule: delete the whole function; X1 and X2 carry its other four parameters. The `PARAMS` name stays in the import line, since editing that line would add a Python line.

## Non-goals

No new parameter, no change of `blocks` or `fmt`, no filter on the uncached HTTP path.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An empty `fields` over HTTP returns key-only items with the filter echo. | X1 |
| B2 | E2 | The store call gives the same key-only reply, and an unfiltered snapshot is unchanged. | X2 |

Line 3 of `docs/KEEPER.md` says that a sent, empty `fields` is a filter (change the line in place; the file is at its line limit). `docs/contract/keeper-contract-v1-routes.md`, `docs/keeper-operations.md` and `docs/keeper-snapshot-staleness.md` each get one sentence. The card's `check_cmd` passes.
