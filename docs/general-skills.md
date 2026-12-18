# General skills and project fits

A project fit links to a reusable skill and records the version it was written
against. The source checkout provides `skills/NAME/SKILL.md`. Its front matter
names the skill and describes it. The general text contains a `Project fit`
section and ends at the `<!-- end general skill -->` marker.

The bundled skills with project-fit markers are `coding-principles`,
`plangraph-planning`, `test-coverage`, `review`, `parallel-work`, and `research`.

```sh
plangraph skill fit "$source" "$project" coding-principles
plangraph skill check "$source" "$project" coding-principles
```

`fit` creates `.claude/skills/coding-principles/SKILL.md` in the existing project
directory. It records the SHA-256 of the general text and preserves any existing
project skill. Fill in the project fit with the relevant commands and scope.

`check` reads both files and exits 0 for `CURRENT`, 1 for `DRIFT`, or 2 for an
invalid or unreadable file. When the general text changes, review it, update
the project guidance where needed, and record the version printed as `current`.
