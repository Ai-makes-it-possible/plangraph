# LE-HOST-READY-REFUSES-DOTTED-LOCAL-HOST-ID-CODING-VM

plan_source: keeper digest for plangraph:LE-HOST-READY-REFUSES-DOTTED-LOCAL-HOST-ID-CODING-VM, writer brief fs1-1124
base commit: f8321a75122029dd7e6daf3793fbce4662d71e07
card SHA-256: d9bbb429cbd9c5b41bfe1caabd864aae7fad16c16bd02c331fe380c41aee9dc1
tree SHA-256: 34ced78a8084787eabe9fe14a218f756c4468302dd65e9ae941deb6285b3fe7b
evidence_after_deploy: host-ready.service exits 0 on a host whose local id holds a dot and writes one record per candidate.

## Objective

Sweep a local registry host whose id holds a dot. The port to Rust carries the fix, because Python is frozen (D-7207).

## Decision sources

`src/plangraph/spawner/host_ready.py::main` adds the local registry host and accepts names matching letters, digits, underscore and hyphen only, so it exits 2. D-7004, D-7005.

## State and ownership

One name rule, shared by the writer of a readiness record and its reader `plangraph/spawner/overflow.py::read_readiness`: a dot is allowed; a path separator and the names `.` and `..` are refused.

## Call paths

E1 `deploy/host-ready/host-ready.service` calls the native sweep. The probes are those of `spawner/host_ready_source.py::probe_host` (tools, tokens, trust), and the record fields stay as read_readiness expects them.

## Reuse

`pg-spawnd steps` for the local probes and `deploy/host-ready` units.

## Tests

A full sweep with a dotted local id writes its record and exits 0; `..` and a name with a separator are refused.

## Non-goals

Changing what readiness admits.

## Acceptance

The Python module is deleted or reduced to the one call. Not implemented in batch fs1-1124: the port does not fit that batch.
