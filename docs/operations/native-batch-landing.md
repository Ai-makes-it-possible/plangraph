# Native batch writer handoff

The native landing component accepts the run-bound writer's checked scope and
its accepted chain vote. It matches the writer run, batch, repository, ordered
item revisions, review basis and Git head. The native supervisor supplies the
live claim check and verification of each counted seat's stored answer, scope
and independent serving witness. The supervisor owns the writer gate, fast-check
receipt, worktree guard and guarded lane push before calling this component.

## Ready pull request and exact CI

Before the forge is called, the publication gate (`pg_worker_core::publication_gate`) checks the
head: the complete `done.d` proof file for a claimed item, an accepted review by a family other
than every writer, and green tests. Each missing one is refused with its own reason and the forge
sees no create. A vote read on an earlier head carries to a head that adds only files under
`done.d/`; any other difference needs a vote on the exact head.

The writer looks up pull requests and verifies the published lane head before it
creates a pull request. It saves the creation intent in
`chain/batch-ready-publication.json` before calling the forge. A replay can adopt
the exact ready pull request once it becomes visible. If the request may have
reached the forge and the listing is still empty, the writer reports the
unresolved intent for reconciliation. Multiple candidates, a draft, or a
differing base, head, repo, branch or review attribution blocks the writer.

The admitted CI classifier supplies the completed workflow run and attempt. The
writer checks the exact PR and workflow against the forge, requires current green
required checks, and requires a passing required job in that workflow attempt.
It re-reads the workflow attempt around the required-check query. A red,
pending, superseded or unreadable result cannot authorize handoff.

## Durable handoff

After rechecking green CI and the current claim, the writer saves the exact
publication identity and workflow attempt in `chain/batch-landing-handover.json`.
It publishes the typed `chain/landing.json` receipt and reads it back in full. A
replay of the same durable evidence reuses the original handoff time and settles
any pending notification. A different tuple stops the step.
The base chain schema projects the PR and reviewed head into `landing.json`; the
private handoff checkpoint carries the branch, accepted vote and
CI attempt until the separate chain schema migration lands.

The legacy runner's last action requires a verified train inclusion and retries
errors from that action. The independent landing component is exported from the
library for integration with a native handoff outcome. The legacy runner retains
its successful terminal join and terminal replay. The coordinator owns the new
runner outcome, the supervisor's authority adapter, the accepted-vote producer,
the shared CI schema and the downstream admission consumer.

The fixtures build their votes in the legacy full form, with seat bodies and no compact summary,
so these landing checks run on what a sender that has not opted in to the compact vote writes.
A vote of either form with one identity counts once.
