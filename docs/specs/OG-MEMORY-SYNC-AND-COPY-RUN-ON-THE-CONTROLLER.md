# OG-MEMORY-SYNC-AND-COPY-RUN-ON-THE-CONTROLLER

plan_source: keeper digest for plangraph:OG-MEMORY-SYNC-AND-COPY-RUN-ON-THE-CONTROLLER, writer brief fs1-1124
base commit: f8321a75122029dd7e6daf3793fbce4662d71e07
card SHA-256: 05bb0b2a170814ac776395be928407c950dddcbbff02df1c4ec50ce188cf7f02
tree SHA-256: fbcf585e63fbc0430ac0387477e59a6f8ecc8232033eb0b0fe0de00bb558ee46
evidence_after_deploy: Two consecutive sync runs and one copy pull on the controller, with their journal lines.

## Objective

Let the outage copy pull fit an ordinary disk and make a failed sync say what failed. The live cause of the sync failure is read from that line.

## Decision sources

`rust/og-memory/src/local_copy.rs::available` took the host disk alarm floor (25 percent of the disk) for a copy capped at 64 MiB. `commands.rs::scan` printed counts only. `http.rs::response_json` capped every answer at 1 MiB, including whole-project reads.

## State and ownership

The copy stays a one-way backup. `OG_MEMORY_SNAPSHOT_MIN_FREE_BYTES` sets the reserve; the default is 1 GiB.

## Call paths

E1 `og-memory snapshot-pull`: `DiskFloor { free_bytes, needed_bytes }`. E2 `og-memory sync`: `first_failure=<error> (<status or transport error>)`; `io.rs::Transport::failure_detail`.

## Reuse

The existing transport, manifest and import accounting.

## Tests

`local_copy_tests.rs::disk_floor_names_free_and_needed_bytes`; `import_tests.rs::a_transport_failure_names_the_status_of_the_first_failed_input`.

## Non-goals

Changing what counts as a transport failure, or the writer graph rules.

## Acceptance

The card check passes. Live: the next sync run either exits 0 or names the status of its first failure; that line is the input of the follow-up fix.
