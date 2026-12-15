## Alpha intake

The native writer hands its last committed head to
`plangraph land-train alpha --repo DIR --head SHA --publish yes` on terminal
success or failure. Intake pins the head under `refs/plangraph/alpha-outbox/`,
serializes integration in the repository's Git common directory, and merges in
a detached scratch clone. A lone `.docs-map` conflict keeps the lines from both
sides. Other conflicts leave alpha in place and record the two heads and paths
under `plangraph/alpha` in the Git common directory. Omit `--publish yes` to
integrate locally. Publication uses Git's regular push hooks.

The affected verification runs after the merge, outside the intake lock. A green
head that contains main can advance `alpha-good`. Writers with an implicit base
start from the fetched `origin/alpha` tip. A card that pins outside the alpha line records
`base_reason`. The `alpha.intake` oversight check reports conflicts,
joined check failures, and writer heads that have waited 15 minutes. The
`feeder.error` check reports unused writer places when work has been ready for
15 minutes.

## Main catch-up on landing ticks

An apply-mode `land-train tick` fetches main and the published alpha branch before
consulting main's CI state. It advances alpha to include the observed main
commit through a regular push. If main contains a single patch already on
alpha and its merge commits introduce no additional changes, conflicting
paths retain alpha's version. Other conflicts preserve the published alpha
branch and leave a durable finding containing both heads and the paths.

A native writer starting from a moving alpha ref retries its base admission
during the catch-up window. A separately pinned lane still receives the
stale-base diagnostic.
