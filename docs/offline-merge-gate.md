# Offline merge gate

`plangraph ci merge-gate FACTS` reads a local JSON facts file once. It prints
`GO <sha>` with exit 0 or `REFUSE <code> <detail>` with exit 1. Both outcomes
use one stdout line and empty stderr. The decision grants no merge authority
and performs no merge, GO-row write, verdict post or Keeper operation.

## Facts and policy

The facts object contains exactly these fields.

| Field | Meaning |
| --- | --- |
| `head_sha_at_check`, `head_sha_now` | Matching full lowercase hexadecimal SHAs |
| `required_checks` | Nonempty list of unique required check names |
| `ci_checks` | Complete latest-per-name list with string fields `name`, `head_sha`, `status` and `conclusion` |
| `seats` | Review records with canonical `family`, raw `verdict` text, boolean `pinned` and an `open_findings` list |
| `writer_families` | Nonempty list of unique canonical writer families |
| `changed_paths` | Nonempty list of literal candidate paths |
| `tier` | `standard` for an eligible candidate |
| `plan_key`, `item_key` | Matching one- or two-component keys |
| `preflight_present` | Boolean record-presence flag |
| `main_changed_production_paths` | Complete main production delta since the CI base |

The collector supplies complete, fresh and attributable facts. Path lists include
deleted paths and both sides of a rename. Evidence paths are case-normalized with
backslashes treated as separators and redundant dot components removed. Glob
characters `*`, `?` and `[` are reserved for door patterns. Lists require unique
paths after normalization.

`required_checks` includes `ci-gate`, `select`, the release's `ci_select::gate::ALWAYS`
jobs and every suite selected by the native CI selector for the union of literal
and normalized candidate paths. Unusable path lists select the full suite floor.
The collector adds any other applicable jobs, including `readme-clean` when required.
Every required check must finish successfully on the exact head. Other supplied
checks must finish on that head with success or a skip.

The installed release embeds the source of both commit-gate door tables from
`tools/ci_commit_gate.py`. The native reader validates each table independently
and matches its globs against normalized paths. The root exceptions are
`roles*`, `scopes*` and `.gitattributes`. Additional protected paths include both
docs-map layouts, deployment files, allowlists, redact/auth paths and gate tools.
Pair the comparison with the reviewed policy revision used for the release.
Live GitHub branch protection, workflow provenance and required contexts remain
the collector's responsibility.

## Refusals

The facts object and each CI or seat record must contain exactly their declared
fields. Validation stops at the first refusal in this order.

1. Invalid facts schema gives `ci_pending`.
2. An invalid or mismatched head gives `head_moved`.
3. Invalid CI record shape gives `ci_pending`. A completed red check on the current
   head then gives `ci_red`, ahead of missing, stale or incomplete CI
   (`ci_pending`).
4. Missing or malformed seat records give `seat_missing`. Pinning gives
   `seat_pinned`. Unknown families and writer overlap give
   `seat_family_is_writer`. Blocking, unknown or more than one LOW finding gives
   `finding_open`. Every seat must independently accept under the offline verdict
   parser, and seat families must be unique. Invalid coverage gives `seat_missing`.
5. Protected, malformed or duplicated changed paths give `gate_path`. Missing or
   malformed door authority also gives `gate_path` when this stage is reached.
6. A tier other than `standard` gives `tier_high`.
7. Invalid or differing item and PLAN keys give `plan_key_mismatch`. Keys match
   `[A-Za-z0-9_.-]+(?::[A-Za-z0-9_.-]+)?`. The component `UNKNOWN` is reserved.
8. An absent preflight record gives `preflight_missing`.
9. An invalid main production delta or overlap with candidate paths gives
   `stale_green`.

String evidence must be printable, nonempty and free of surrounding whitespace.
The offline verdict parser takes the last eligible verdict line outside fenced
or quoted examples. Offline coverage grants no recorded review credit.

## Wire format and parity

The decoder processes the entire strict UTF-8 JSON document before deciding. It
rejects trailing JSON, duplicate keys at any depth, bare nonfinite tokens,
numeric overflow, unpaired surrogate escapes and 128 or more simultaneously
open arrays or objects. Correctly paired surrogate escapes and a depth of 127
are valid. Wire failures, unusable files and invalid invocations give
`REFUSE ci_pending facts unavailable or invalid`.

The [recorded fixture](../rust/plangraph-cli/tests/fixtures/merge-gate-parity.json)
captures GO and REFUSE controls from the pinned Python command. The native
CLI test compares stdout, stderr, exit code and facts-file preservation.
With mismatched heads, CPython reached `head_moved` even when an unused field
contained a nonfinite token, overflowing number, lone surrogate or a container
at depth 128. The native wire test confirms the generic refusal for those
inputs and confirms `head_moved` for their valid depth and surrogate controls.
