# PIPELINE-SPAWNER-DOC-CAP-RECHECK

- plan_source. Original pipeline-plan-1110 batch brief for this item, SHA-256 736b095c5b373e1d2379bb94e57b5e07375b3fa9cabc49fbd3c7008e522d2674.
- base commit. b4d87d161981e440dbc4c97ada4ea11dca9828a1
- card SHA-256. 02f2f31ddec1598dd8cea379d7d962046be05d16eaabff1ad91cf67ba3f30cd0
- tree SHA-256. a288b538006762f2f4940caedc1bc0934ca25af7e861ccfc3d83c56340808c91
- evidence_after_deploy. Operator measurement only. Attach the measured revision, count, cap and checker result to the item using the evidence record.

## Objective

Record whether the spawner document fits the 668-line cap on pinned main.

## Decision sources

- D1. The supplied plan gives 655 lines as the comparison baseline. Measure the Git blob at the pinned revision. The checker sets the 728-line ceiling and the 60-line reserve at `tools/check_file_size.py:55` and `tools/check_file_size.py:56`. Use the existing document-headroom mode.
- D2. Plan C3 requests a fresh count only. The older incident discussed pre-push and queue changes. Those changes are separate from the measurement.

## State and ownership

The operator owns the evidence. Record the resolved revision, measured count, effective cap, checker summary and exit status in `docs/specs/PIPELINE-SPAWNER-DOC-CAP-RECHECK.evidence.md` and attach that record to the item. The evidence record is the sole writable deliverable. Leave the task open if inputs are unavailable or the checker fails.

On landing, the evidence records one pinned measurement, while existing data, runs, installed units and open PRs continue under the same cap and policy.

## Call paths

- E1. Run the card command from the repository root. Count records in the pinned Markdown blob with awk, including a final line without a newline. Run the existing pinned checker with document headroom and record the result.

## Reuse

- R1. Serves B1. Reuse `tools/check_file_size.py::main` with its existing head and document-headroom options. The pinned Markdown blob uses newline-delimited text.

## Tests

The measurement uses the existing checker and the pinned input. No source or fixture changes are needed.

## Non-goals

The cap, source document, policy files, pre-push check and queue policy stay outside this operator measurement.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The operator records the revision, measured line count, effective cap and successful checker result. | judged E1: measurement uses existing policy / checker exits zero and the count is at most 668 / attach command output and the evidence record |

On failure, retain the check output without editing the cap or its document.
