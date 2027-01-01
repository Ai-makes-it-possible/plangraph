# Start a named feeder pick

On the Linux computer that stored the pick, run `plangraph feed start-pick ID`
from the selecting checkout. Get `ID` from `waiting_pick.id` in
`plangraph feed --once --readback --live-facts`. Use the same repository, policy
and house rules as the selecting tick. The command requires the existing local
trial setting (`live = false`) and the CI and landing command environment used
by the selecting tick. The timer continues to record picks only.

The hand command reevaluates the named item and compares the live inputs to its
sealed card and brief. A changed input is reported by field. Effective fetch and
push addresses go through the same credential check used when storing the pick.
The native owner verifies the booking before claiming and checks the Keeper
prerequisites, item revision and epoch, landed spec, stop file, trial setting and
pick age again before releasing its supervisor into `batch-steps`.
Registration compares the prompt with the booked brief, which carries the attempt's own report
path, and refuses a changed prompt before any claim. The budget of a named start is reserved and
settled with the login that took the claim. A start that died after its history anchor but before
its journal row is a first attempt again.

The feeder books a fresh run ID and `reviews/status-pick-<run-id>/status.txt`
before invoking the spawner. `starts.jsonl` records the booking and the matching
owner result. The `feeder.shadow` check raises its existing live-start alarm when
the run has no permission for its report path. A live or landed attempt blocks a
second start and the refusal names its run. A failed attempt can be retried after
its owner releases the claim and the pick still passes the same checks. If the
launch outcome is unknown, its booking holds the pick until the owner outcome
can be verified. Refusals returned by the owner retain the owner's wording.
