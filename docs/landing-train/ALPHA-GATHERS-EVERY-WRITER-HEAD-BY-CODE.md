## Alpha intake

This is the retired intake path. New work follows the
[pull request and merge queue rules](../../AGENTS.md#branches-and-landing).

The native writer hands its last committed head to
`plangraph land-train alpha --repo DIR --head SHA --publish yes` on terminal
success or failure. Intake pins the head under `refs/plangraph/alpha-outbox/`,
serializes integration in the repository's Git common directory, and merges in
a detached scratch clone. Mapping fragments for distinct sources merge independently.
The candidate's committed policy must validate before alpha advances. A lone legacy
`.docs-map` conflict can still combine independent additions during rollout.
Conflicting edits to the same source require a resolution. Unresolved conflicts leave alpha in place and record the two heads and paths
under `plangraph/alpha` in the Git common directory. Without `--publish yes`, intake integrates locally. Publication uses Git's regular push hooks.

The affected verification runs after the merge, outside the intake lock. A green
head that contains main can advance `alpha-good`. Writers with an implicit base
start from `alpha-good`. A card that requests a different work base records
`base_reason`. The `alpha.intake` oversight check reports conflicts,
joined check failures, and writer heads that have waited 15 minutes. The
`feeder.error` check reports unused writer places when work has been ready for
15 minutes.
