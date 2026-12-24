# OG-MEMORY-SYNC-AND-COPY-RUN-ON-THE-CONTROLLER

- plan_source. Item text for `plangraph:OG-MEMORY-SYNC-AND-COPY-RUN-ON-THE-CONTROLLER` in writer brief fs1-1124, SHA-256 c2b6b9419928efdbf8a3cccc922337a04fa285258544d3be7ef54551f241b772.
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. b30e658f3ccc4cef9993ce26ab902330fc7642d5e6d6822825e7f70f7f847817
- tree SHA-256. 4a7368c2cc0ab295f58d2aadc14bec3cbe1a77dd3906677d71b6f5904584aac3
- evidence_after_deploy. Two consecutive sync runs and one copy pull on the controller, with their journal lines.

## Objective

Let the outage copy pull fit an ordinary disk and make a failed sync say what failed. The live cause of the sync failure is read from that line.

## Decision sources

On base, `rust/og-memory/src/local_copy.rs::available` takes the host disk alarm floor (25 percent of the disk) for a copy capped at 64 MiB, `commands.rs::scan` prints counts only and `http.rs::response_json` caps every answer at 1 MiB, including whole-project reads.

## State and ownership

The copy stays a one-way backup. `OG_MEMORY_SNAPSHOT_MIN_FREE_BYTES` sets the reserve; the default is 1 GiB. The transport keeps the cause of a failed write across the read-back that resolves it.

## Call paths

- E1. `og-memory snapshot-pull`.
- E2. `og-memory sync`: `first_failure=<error> (<status or transport error>)` from `io.rs::Transport::failure_detail`.

## Reuse

The existing transport, manifest and import accounting.

## Tests

- X1. E1, changed. cargo target lib::local_copy::tests::disk_floor_names_free_and_needed_bytes. Asserts B1's observable result.
- X2. E1, changed. cargo target lib::local_copy::tests::a_copy_larger_than_the_free_room_names_the_disk_figures. Asserts B1's observable result.
- X3. E2, changed. cargo target lib::import::tests::a_transport_failure_names_the_status_of_the_first_failed_input. Asserts B2's observable result.
- X4. E2, changed. cargo target lib::import::tests::a_rejected_write_names_its_status_after_the_read_back. Asserts B2's observable result.
- X5. E2, changed. cargo target lib::http::tests::a_redirect_records_its_status. Asserts B2's observable result.
- X6. E2, changed. cargo target lib::http::tests::an_answer_over_the_limit_keeps_its_cause. Asserts B3's observable result.

## Non-goals

Changing what counts as a transport failure, or the writer graph rules.

## Acceptance

The card check passes. Live: the next sync run either exits 0 or names the status of its first failure; that line is the input of the follow-up fix.

| ID | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A copy that does not fit fails with the free and needed bytes. | X1 X2 |
| B2 | E2 | The failure names the status of the first failed request, also for a redirect and for a rejected write. | X3 X4 X5 |
| B3 | E2 | An answer over the size limit is reported as such, not as bad JSON. | X6 |
