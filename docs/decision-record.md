# Decision rows

## Read decision text

```
plangraph decision text [--data-repo DIR] [D-ID...]
```

Read the complete decision document from the configured source. With `log`,
the command fetches protected main from the data repository's origin using the
caller's noninteractive Git credentials. `--data-repo` defaults to
`PLANGRAPH_DATA_REPO`. With `keeper`, the command reads the complete document
from the Keeper and accepts `--data-repo` for compatibility.

Pass IDs, such as `D-209`, to print only those rows, once each in document order.
ID matching ignores leading zeros and compares letter suffixes exactly. The
output preserves the original row bytes and line endings. Stderr warns about
retirement for numeric IDs when a later decision uses `Supersedes`, `Corrects`,
`Withdraws` or `Replaces` followed by the ID, or when the selected row opens with
the corresponding `… by D-ID` form. A missing or ambiguous ID, a partial document
or an unavailable source fails with a diagnostic and empty stdout. A row can
be inactive even when stderr is silent. Use the relevant GO or waiver gate to
check whether a row still authorizes an action.

Rust decision readers use rows outside code fences and reject the whole log
with the opening line number if a fence lacks a closing marker of the same
character and at least the same length. New decision numbers still count IDs
anywhere in the document, including quoted rows.

## Check a spawn-base waiver

```
plangraph decision check-spawn-base D-ID BASE ORIGIN
```

Spawner admission calls this check for a card's `base_decision` when the
checkout is known to lag origin. With the `log` source, set
`PLANGRAPH_BASE_DECISIONS_FILE` to the path of the log in its Git checkout.
The check fetches protected main and reads the configured blob at the fetched
commit. With the `keeper` source, it reads the complete Keeper document using
the configured profile.

The decision number must occur once outside quoted blocks. Its decision cell
must carry `Source: operator`, `Waives: spawn-base:BASE` and `Origin: ORIGIN`
with the exact commit IDs. A withdrawal, duplicate or missing row, incomplete
document, unreadable source or scope mismatch exits nonzero with a reason on
stderr. The command writes no decision text to stdout.

## Decision record

```
plangraph decision record --project NAME --by NAME --text TEXT [--why TEXT] [--data-repo DIR]
```

With the default `log` source, one row `| D-N | project | text | by | why |` becomes the newest entry of
`router/docs/decisions-log.md` in the data repository. `--data-repo` defaults to
`PLANGRAPH_DATA_REPO`; an empty value is refused. The command prints `D-N on main <commit>` and exits 0, or
`D-N not on main: <reason>` and exits 1.

The values are refused, never escaped (exit 2): each is one line without `|`, `GO-KEYS` or
`NO GO`; `--project` matches `[A-Za-z0-9._-]{1,64}`; `--why` may be empty. GO rows are
written by the landing commands only. Before reserving an ID, the writer verifies
that exactly one row with the requested cells will appear outside fences.

## Ids and repeated calls with the log source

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

Import previews the pinned log, SHA-256, line counts and next ID. Both modes read origin
reservations with the caller's noninteractive Git credential helper and a 20-second deadline.
Errors distinguish login, connection and response failures when Git can identify the cause.
Use `--next` for separately reserved ranges. With `--apply`, import checks for open decision
or GO row pull requests before staging line-sized batches. For router and all-project L1
imports, the Keeper fetches its protected main and checks the requested commit and bytes against
that tip. It refuses an unavailable proof or a newer receipt published during the fetch.
It publishes only when the rebuilt document matches the protected bytes. A replay with
the same commit, bytes, sequence and effective ID floor returns the current receipt.
An all-project L1 can archive the protected log and its reserved range. Use the
router profile for a reservation above that range.

Export writes an imported Keeper document to stdout or atomically to the requested file,
preserving an existing file's permissions. An L1 may receive a filtered document.
Use `--partial` for a visibility-limited export.
Authority checks require a complete document. Ledger commands and landing authority checks use
the router profile in `site.toml` when both `PG_URL` and `PG_TOKEN_FILE` are unset.
Process settings override `plangraph.env`. Set both values for an explicit login, and
use a credential with full decision visibility for a landing authority check.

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
   The Keeper document supplies decision evidence and rule 3.37.
   Feeder grants, owner incidents, oversight's operator-order check, the spawn-base waiver and OmniRoute use the Keeper even when
   `PLANGRAPH_BASE_DECISIONS_FILE`, `PG_OVERSIGHT_DECISIONS_LOG` or `AUTOOS_DECISIONS_LOG`
   is set. The review-seat override uses the operator-order index and the
   local oversight mint uses the separate typed `decisions` table.
5. Record a decision and publish a GO. Save the IDs and check that the log has no
   decision commits for 24 hours while the Keeper records at least one row.

With the Keeper source, `decision record` prints `D-N in the Keeper seq <n>`.
It accepts `--data-repo` for compatibility. The landing commands read and write the
ledger, and keep the existing GO validation. Grant checks and the shadow decision
feed also use the configured source. Match the source across clients and the Keeper
before resuming writers. A migration GO must bind the actual batch PR and head.
Its project cell must be the repository name, such as `project`, or the full
`owner/project`. The authenticated router principal must record that approval through the Keeper's
`POST /v1/decision_rows` with `kind = "go"`. For a corrected finished GO with
changed evidence, first withdraw or supersede the earlier GO in a decision row.
On retry, `land-train finish` and `go-publish` use active GOs and refuse to
restore a withdrawn GO through the Git log or a retired Keeper receipt. Finish
checks the withdrawn approval's PR, head, merge commit and CI run. A list
in a withdrawal retires every named earlier decision, including live feeder
grants, named merge-close grants, and idle-claim holds. A scoped writer needs
authority over each decision in the list. An L1 can record plain decisions, scoped GOs,
`Closes:` for its own items and retirement of local decisions that carry no router authority.
The Keeper reserves every `Waives:` spelling recognized by the decision reader for the router,
including when an L1 tries to retire a waiver in the imported log.
Claim and ready use the newest retirement that applies to the item's project.
A scoped retirement can also apply in the cited decision's project when the writer
serves that project, even if the retirement row names another project.
A bare premise reference can name a local item whose ID another project also uses.
Only the router can record an idle-claim hold, a live feeder grant or a migration GO.
A hold must name a key, an integer epoch and an RFC 3339 expiry. A row's cells must
preserve the exported table's structure. GO statements and GO-KEYS require
`kind = "go"`. If the router records a decision already
written by an L1, the router's receipt has its own ID and author.
Keeper-backed landing checks use the authenticated router approval for migration.
OmniRoute accepts a Keeper decision ID only from the router or protected log history.

Keeper startup compares every byte of the protected log and the receipt digest
with the document reconstructed through the receipt's saved sequence. Later Keeper
rows appear in the live document. During an origin outage, startup verifies the
remembered tip for that origin. The tracking ref must still point to that commit
or a descendant with identical log bytes. Both decision sources log the
remembered commit and comparison result. Keeper mode also logs the receipt ID.
Protected fetches require Git 2.41
or newer for `git fetch --porcelain`. Keep the log-edit refusal active for the
entire switch.

To return to Git, pause decision writers and drain each shadow collector through
the exported sequence. Remove the log-edit refusal and land the full Keeper export
on protected main. Record its commit and sequence in each client's
`[keeper.decision_rollback]` table with `commit` and `seq`, then fetch that commit
into each collector's tracking ref. Compare the protected log with the export and
set the Keeper and clients to `log`. A Keeper restarting on the log source with
ledger rows needs a reachable origin or the remembered proof described above.
Run one collector scan before downgrading to a binary that expects Git bookmarks.
Remove `decision_source` and the `[keeper.decision_rollback]` table from each
`site.toml` before starting an older program that predates those settings.

With a backlog and a Git decision log near the 64 MiB limit, the shadow
decision feed can spend its 20-second deadline rereading and reparsing the log
on every scan without advancing its bookmark.

Carry-forward keeps the full base and each saved row. If an import refuses
changed bytes, keep the source on `log` and pause writes during repair. List each
changed or missing line and each repeated occurrence in the repair pull request,
with its commit, affected row or line and proposed disposition. Get the operator's
disposition for existing row edits, restore the preserved bytes and record approved
effects as new rows. Land the repair and verify a fresh import before enabling the
log-edit refusal or selecting `keeper`.
If the stored document has an unclosed fence, pause decision writes and save
later rows before restoring the backup or changing sources.

1. Inspect a verified backup from before the bad import. Use the highest `seq`
   in its `decision_rows` as `N`, or zero if it has no rows or predates the ledger.
   From the running Keeper on `keeper`, save the `seq` and `line` values returned
   by `GET /v1/decision_document?since=N` with full decision visibility. If Keeper
   no longer starts, read `seq` and `line` from `decision_rows` in the current
   database for rows with `seq > N`. In both cases, save `kind` and `recorded_by`
   for those rows from `decision_rows`. Use the recorded principal's role to
   identify native router rows. For a `carried` row, `recorded_by` identifies the
   importer. Save the decision ID reservations, including the highest `next_id`
   in the current database's `decision_imports`.
2. Restore the verified backup under an operator-approved recovery plan that
   accounts for other Keeper state written since the backup. Repair the protected
   log, preserving the backed-up decision document if it has an import. The
   import stores newly recovered lines as `carried` rows or as full-base lines,
   which drops their original ledger provenance. Have the operator decide
   whether to include each saved row without verified router authorship before
   it enters the protected log. Insert the saved lines selected for recovery
   verbatim, highest sequence first, before older Keeper rows.
   The ledger inserts rows after the first `|---` line in its full base, or after
   the last base line if there is no separator. With writes paused, remove the
   log-edit refusal and land the repaired log on protected main before selecting
   `log` or running `decision import`. Startup on `log` requires a valid protected
   log with matching stored rows when the restored database has ledger rows.
3. Set `"decision_source": "log"` in the Keeper configuration and
   `decision_source = "log"` under `[keeper]` in every client's `site.toml`, then
   start the Keeper. If the backup predates migration 31, use the protected
   migration GO to install the ledger schema. Preview and apply `decision import`
   with `--commit` set to the current protected main tip. Use the router's `--next`
   option for any saved reservation floor above the log and remote reservations.
4. Verify the imported bytes against the protected log and re-enable the
   log-edit refusal. Switch the Keeper configuration and every client's
   `site.toml` back to `keeper`. Have the authenticated router re-record any saved
   GO that is still needed as a new `kind = "go"` row through
   `POST /v1/decision_rows`.
