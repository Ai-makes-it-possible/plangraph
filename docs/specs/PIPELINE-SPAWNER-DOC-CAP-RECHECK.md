# Recheck the spawner document on pinned main

plan_source: Supplied `plangraph:PIPELINE-SPAWNER-DOC-CAP-RECHECK` digest, pipeline plan C3 and section 3.6.
base commit: b4d87d161
card SHA-256: 7cc67a5df4023b15627a8ca41beda610cda5dd689d78886ae0516baaf04137c2
tree SHA-256: 221c9a74f1f4f5ce46327e8798c09120a758d64d2cb4c2fd739a65771ebb1e83
evidence_after_deploy: No deployment. The operator attaches the measured revision, count, cap, and check output and exit status to the item.

## Objective

Record whether `docs/SPAWNER.md` fits the unchanged 668-line cap on the pinned main revision.

## Decision sources

The supplied plan gives 655 lines as the planning baseline. The current count comes from the Git blob at the pinned revision. `tools/check_file_size.py:55` and `tools/check_file_size.py:56` set a 728-line document ceiling and reserve 60 lines. `tools/check_file_size.py::limit_violations` applies the reservation with `--doc-headroom`. The December 19 incident describes a pre-push and merge-queue proposal. The supplied C3 scope calls for a fresh measurement only.

## State and ownership

This is an operator task. The operator owns the evidence and records the full resolved revision, measured line count, effective cap, checker summary, and exit status. The checker runs against Git objects with `--head` and the write set is empty. Missing input or nonzero check status leaves the task open.

## Call paths

E1. Run the card command from the repository root. It resolves the pinned main revision, prints the full revision and measured line count from that blob, runs the existing checker with document headroom enabled, and prints its exit status.

## Reuse

Reuse `tools/check_file_size.py::main` with `--head` and `--doc-headroom`. Count the pinned blob with the same text line splitting used by the checker. The plan baseline is comparison context.

## Tests

X1, existing check. Drive E1 through `tools/check_file_size.py`. Compare the measured count with 668 and require the existing checker to exit zero. No test or fixture changes are required.

## Non-goals

The cap, document, baseline policy files, pre-push checks, and queue policy are outside this operator task. No writer dispatch or deployment is needed.

## Acceptance

B1. Record the E1 output and the X1 result. Accept when the reported count is at most 668, the checker exit is zero, and the operation makes zero policy changes. Retain failing output without changing the cap or the document.
