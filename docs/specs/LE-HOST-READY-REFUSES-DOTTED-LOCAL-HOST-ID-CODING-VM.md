# LE-HOST-READY-REFUSES-DOTTED-LOCAL-HOST-ID-CODING-VM

- plan_source. Item text for `plangraph:LE-HOST-READY-REFUSES-DOTTED-LOCAL-HOST-ID-CODING-VM` in writer brief fs1-1124, SHA-256 3c61e8f20537166f10f3a167ec3b69b0ce2bb971219c2c679bdbe038fcb74d96.
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. 85f793e76573bd9f9d0a03abeb59d6f77129044d1b751eacca00c557e4d7d5e2
- tree SHA-256. d8c6ff20d758a28082c9a68101868123ebe6a6da23240dc8cc38a0527793a7be
- evidence_after_deploy. host-ready.service exits 0 on a host whose local id holds a dot and writes one record per candidate.

## Objective

Sweep a local registry host whose id holds a dot. The port of the sweep to Rust carries the fix, because Python is frozen (D-7207).

## Decision sources

`src/plangraph/spawner/host_ready.py::main` adds the local registry host and accepts names matching letters, digits, underscore and hyphen only, so it exits 2. D-7004, D-7005. Not implemented in batch fs1-1124: the port does not fit that batch.

## State and ownership

One name rule, shared by the writer of a readiness record and its reader `src/plangraph/spawner/overflow.py::read_readiness`: a dot is allowed; a path separator and the names `.` and `..` are refused. `host_ready.py` stays the spawner library: `launch_spec.py` imports `harness_path` and `overflow.py` imports `fresh`, the lease and the admission functions from it. Only the bare sweep of `main` and `check_host` are deleted; its other options stay.

## Call paths

- E1. `deploy/host-ready/host-ready.service` calls `plangraph host-ready`. The probes are those of `spawner/host_ready_source.py::probe_host` (tools, tokens, trust) and the record fields stay as `read_readiness` expects them.

## Reuse

`pg-spawnd steps` for the local probes and the `deploy/host-ready` units.

## Tests

- X1. E1, changed. cargo target host_ready::a_dotted_local_id_is_swept_and_writes_its_record. Asserts B1's observable result.
- X2. E1, changed. cargo target host_ready::path_like_host_names_are_refused. Asserts B2's observable result.

## Non-goals

Changing what readiness admits. Porting the library functions of `host_ready.py`.

## Acceptance

The unit runs the Rust sweep, the Python sweep is deleted and every importer of `host_ready.py` still resolves.

| ID | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A full sweep with a dotted local id writes its record and exits 0. | X1 |
| B2 | E1 | The names `..` and any name with a separator are refused. | X2 |
