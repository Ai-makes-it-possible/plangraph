# Scheduled computed-GO landing

`plangraph land-train tick` accepts an optional `computed_go_request` path in
its JSON configuration. The file names one train to consider before starting a
new selection. If the file is absent, the tick continues its normal closing
work. Publish or withdraw the request atomically.

The request's `proof` object contains the `go-collect` flag names without
leading dashes, with string values. Supply `manifest`, `open`, `freeze`,
`result`, `parts`, `pr`, `ci-run`, `attempt`, `data-repo`, `item`, and
`review-run`. Supply `resolution-log` and `protected` when the replay requires
them. The tick replays the train, checks its delta review, and collects live
evidence from the forge and the [configured decision source](decision-record.md). The computed GO must
bind the exact repository, PR, base, head, tree, manifest, CI run and attempt.
Collection excludes retired computed and migration approvals. A withdrawal can
name several decisions, for example `Withdraws D-8000 and D-8002`.
GO approvals require an unquoted row. An unclosed fence makes the whole log
unreadable, and collection and publication refuse until it is closed.
If only a retired row matches the computed GO, `go-publish --apply yes` refuses
to publish that cell again. A matching active row keeps its existing D-id.

Start with tick `mode` set to `shadow`. The `would_land` record includes the
PR, base, head, tree and observation time. Compare those fields with three
hand-merged trains and record the PR numbers before enabling scheduled landing.

For an apply-mode request, add a `land` object with the existing batch name
as `batch` and the path to its exact-head approval as `approval`. A rise in the
required or installable schema version needs a migration GO. Supply the
`go_row` path with the Git log source. With the Keeper source,
record the [batch migration GO](decision-record.md#switch-the-decision-source) in
the ledger. The Keeper approval must still be active when the tick selects it.
The tick delegates to `merge_batch land` with that batch and PR. Its
existing protection, CI and settlement checks still apply. Retire the request
after the train lands.
