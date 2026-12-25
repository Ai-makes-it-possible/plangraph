# Decision rows

## Decision record

```
plangraph decision record --project NAME --by NAME --text TEXT [--why TEXT] [--data-repo DIR]
```

One row `| D-N | project | text | by | why |` becomes the newest entry of
`router/docs/decisions-log.md` in the data repository. `--data-repo` defaults to
`PLANGRAPH_DATA_REPO`; an empty value is refused. The command prints `D-N on main <commit>` and exits 0, or
`D-N not on main: <reason>` and exits 1.

The values are refused, never escaped (exit 2): each is one line without `|`, `GO-KEYS` or
`NO GO`; `--project` matches `[A-Za-z0-9._-]{1,64}`; `--why` may be empty. GO rows are
written by the landing commands only. A row the readers of the log would not count, for
example one inside a code fence, is refused before an id is taken.

## Ids and repeated calls

An id is reserved by creating `refs/decision-ids/D-N` on the data remote, which succeeds
for one caller only. The reservation holds a digest of the four values without the space
around them, so the same call
made again keeps its id: after a stop, a red check or the 30 minute wait it goes on with
its own branch `decision/D-N` and pull request, and when the row is on `main` it only
prints it. Two identical calls at once on one clone publish one after the other.

When another row lands while the checks run, the command rebuilds its own branch from the
new `main`; it never edits or removes another row. When `main` holds D-N with another text,
it takes a new id.

The command needs a clone of the data repository with a commit identity, push access for
`decision/*` and `refs/decision-ids/*`, and the GitHub CLI. The data workflow it waits for
is that of the landing commands (`PG_LAND_DATA_WORKFLOW`).
