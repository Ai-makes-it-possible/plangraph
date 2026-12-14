# General skills and project fits

Plangraph publishes six reusable skills under `skills/`: coding practices
(`coding-principles`), planning (`plangraph-planning`), testing and CI
(`test-coverage`), review (`review`), parallel work (`parallel-work`), and research
(`research`). Each skill's `Project fit` heading lists the choices a project makes.
The `<!-- end general skill -->` line ends the general text. Plangraph's own guidance
below that line applies when working in this repository.

Record where agents can find the Plangraph source checkout in the project's agent
instructions. Use that checkout as SOURCE and the existing project's directory as
PROJECT. Pass one general skill name per command.

```sh
plangraph skill fit "$source" "$project" test-coverage
plangraph skill check "$source" "$project" test-coverage
```

`fit` creates `.claude/skills/test-coverage/SKILL.md` in PROJECT and refuses to replace
an existing file. The new file points to the general skill by name and records the
SHA-256 of the general text as its version. Fill in its `Project fit` section with the
project's commands, thresholds, and scope. Keep local paths to the Plangraph checkout
in your environment or project instructions so the fit can travel with the repository.

`check` is read-only. It exits 0 for `CURRENT`, 1 for `DRIFT`, and 2 when the source
or fit could not be read or validated. Only general text contributes to the version,
so changes to Plangraph's local fit leave other projects current. On drift, review the
updated general skill and adjust the project guidance where needed. Replace the
`General version` value with the version printed as `current` and rerun the check.
For an existing hand-written skill with the same name, generate a fit in a scratch
project and transfer its reference and version after reviewing the general skill.
