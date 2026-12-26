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

## Import and export

```
plangraph decision import --data-repo DIR --commit SHA [--next N] [--apply]
plangraph decision export [--out FILE] [--partial]
```

Import previews the pinned log, its SHA-256, its line counts and the next ID. That ID
includes reservations on the data repository's origin. Use `--next` for separately
reserved ranges. With `--apply`, the command checks that the forge shows no open
decision or GO row pull requests, then stages the log in line-sized batches. The Keeper
publishes the import only when the rebuilt document matches the received bytes.
An identical import returns the original receipt.

Export writes the Keeper document to stdout or atomically to the requested file.
An L1 may receive a filtered document. Use `--partial` for a visibility-limited export.
Authority checks require a complete document. The ledger verbs use the effective
`PG_URL` and `PG_TOKEN_FILE`, or the router profile in `site.toml`.

## Switch the decision source

1. Install the release on every host. Authorize `MIGRATION 31` and apply it with
   `plangraph keeper-restart --deployment-state`.
2. Enable the data repository check that refuses decision-log edits and check that no
   decision or GO row is waiting in an open pull request.
3. Preview and apply the import at the protected main commit. Export it and compare
   the bytes and SHA-256 with the original log.
4. Set `"decision_source": "keeper"` in the Keeper configuration and
   `decision_source = "keeper"` under `[keeper]` in every client's `site.toml`.
   The Keeper checks each row on origin's main against the ledger before serving.
   The configured `decisions_file` still supplies rule 3.37.
5. Record a decision and publish a GO. Save the IDs and check that the log has no
   decision commits for 24 hours while the Keeper records at least one row.

With the Keeper source, `decision record` prints `D-N in the Keeper seq <n>`.
It accepts `--data-repo` for compatibility. The landing commands read and write the
ledger, and keep the existing GO validation. Grant checks and the shadow decision
feed also use the configured source. Match the source across clients and the Keeper
before resuming writers.

To return to Git, pause decision writers, remove the data repository's log-edit
refusal, and commit the full Keeper export as the decision log. Compare the
protected log with the export before setting the Keeper and client sources to
`log`. Complete the export and commit before restarting an older binary as well.
