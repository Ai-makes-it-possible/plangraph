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
output preserves the original row bytes and delimiters. The command requires
UTF-8 with LF line endings and rejects NUL and carriage returns. Stderr warns about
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
with the exact commit IDs. Each marker must end at whitespace or the end of
the cell. A letter, digit, underscore or hyphen immediately before a marker
prevents a match. For example, `Not-Origin:` cannot supply `Origin:`.

The historical reader's logical line boundaries
apply to withdrawals as well as waiver rows. The reader recognizes decimal
digits in retirement references as Keeper does. Its 4,300-digit limit also applies
to numeric decision IDs. A withdrawal, duplicate or missing row, incomplete
document, unreadable source or scope mismatch exits nonzero with a reason on
stderr. The command writes no decision text to stdout.

The standalone Store uses `plangraph decision oversight-store-grant` to verify the decision ID
and scope. For a log source it supplies the configured file so the reader checks the protected version.
For a claimed item with Git evidence, `plangraph decision check-claimed-close` returns the protected
main commit and the matching row together. Use the exact ID from the log. An unreadable or ambiguous
row cannot prove closure.

The Rust test `decision_port_invocations` checks all six Python calls against
the same invocation parser that runs during publication. Run it when changing
a decision command or its arguments. Include the decision row authority tests
in `cargo fmt --check` alongside the production code.

Install the new `plangraph` before using the updated checkout. A missing or failing command stops
delivery before any send. Both `saved-seat-order` and `ready-seat-order` require a binding object
that matches the seat record. First delivery also checks the head, item key and review run.
Before sending a verdict, including a first delivery from a saved payload,
verify the operator order again for the actual Keeper endpoint. When the
review command supplies only a Keeper URL, its configured router profile
can supply the read credential for that same URL.

The saved-delivery regression checks two failures separately. With no
`plangraph` on the search path, the caller exits with status 2. With a
runnable command that exits unsuccessfully, delivery also stops before
contacting the Keeper.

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
Git GO collection, publication readback, and finish resume require a visible
physical row. LF and CRLF both delimit physical Git rows. Unicode separators
inside those rows still affect fence and withdrawal interpretation. Physical
rows also retain their role in the conflict checks when a fence quotes them.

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
imports, the Keeper uses its isolated Git transport to fetch protected main,
read remote reservations, and check the requested commit and bytes against that tip. It refuses an unavailable proof or a newer receipt published during the fetch.
It publishes only when the rebuilt document matches the protected bytes. A replay with
the same commit, bytes, sequence and effective ID floor returns the current receipt.
An all-project L1 can archive the protected log and its reserved range. Use the
router profile for a reservation above that range.

Export writes an imported Keeper document to stdout or atomically to the requested file,
preserving an existing file's permissions. An L1 may receive a filtered document.
Use `--partial` for a visibility-limited export.
Authority checks require an explicit complete-view marker and a zero withheld count.
Keeper incremental reads reuse validation for the same committed position and
for single-line appends at an already validated table boundary. A new import
requires validation before those reads serve it. Ledger commands and landing authority checks use
the router profile in `site.toml` when both `PG_URL` and `PG_TOKEN_FILE` are unset.
Process settings override `plangraph.env`. Set both values for an explicit login, and
use a credential with full decision visibility for a landing authority check.

A router can recover the bytes of the latest verified import with
`plangraph decision export --verified-receipt`. This export stops at the
receipt's sequence and checks its SHA-256. A malformed fenced example
still blocks authority reads, normal export and source activation.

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
   is set. Review-seat overrides cite an active, unique decision with
   `operator` in its `By` column. Oversight grants also require the
   whole `Waives: oversight-live` scope in the decision cell. The local
   mint uses one loaded Keeper configuration for both phases. The log
   source reads the protected version of its `decisions_file`. The Keeper
   source reads through the connection used by the issuer. The file is
   replaced before rotation as before. A definite phase-two refusal
   restores a previous file at that path.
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
Scoped Keeper document reads and sequence pages return a row only when the exact
physical occurrence is visible in both readers and its project is in scope.
Sequence pages advance across withheld rows and report their count.

Keeper startup compares every byte of the protected log and the receipt digest
with the document reconstructed through the receipt's saved sequence. Later Keeper
rows appear in the live document. During an origin outage, startup verifies the
remembered tip for that origin. The tracking ref must still point to that commit
or a descendant with identical log bytes. Both decision sources log the
remembered commit and comparison result. Keeper mode also logs the receipt ID.
Protected fetches require Git 2.41
or newer for `git fetch --porcelain`. Keep the log-edit refusal active during
the switch, with the limited exception for a paused repair below.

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

The shadow decision feed verifies the protected tip, then reads bounded pages
of Git history. It checkpoints completed commits when a page hits the deadline
and emits rows made visible by fence changes even when their bytes stay the same.

Carry-forward keeps the full base and each saved row. If an import refuses
changed bytes, keep the source on `log` and pause writes during repair. List each
changed or missing line and each repeated occurrence in the repair pull request,
with its commit, affected row or line and proposed disposition. Get the operator's
disposition for existing row edits, restore the preserved bytes and record approved
effects as new rows. Lift the log-edit refusal only to land the repair, with
writers still paused. Enable it again and verify a fresh import before selecting
`keeper`.

If the stored base has an unclosed fence and saved rows, the router can import
a repaired protected log that adds only the missing closing delimiter after
the complete stored base. This preserves the original opener and its info string. Every existing table line must keep its visibility in
both readers. If the repair would change the effect of an existing row, get
the operator's disposition and record any approved effect as a new row.
Keep the saved rows visible, byte-identical and in their stored order at the
table boundary. A successful import verifies the complete rebuilt log and
keeps the saved rows' sequences and authorship.

The Keeper and every Rust reader that parses the stored decision document refuse
it if a code fence is left open. Imports validate the whole document before
publication, and new ledger entries are single-line table rows. Repair is one
operation planned by the operator with the router. First stop decision writers
and take a copy of the current database. Save every row written after the backup
selected for repair, with its `id`, `seq`, `line`, `kind` and `recorded_by`.
Every saved row stays in the repaired log unless the operator decides otherwise.
A row that withdraws, supersedes, corrects or replaces another is never left out
unless that retirement is recorded again before writers resume. The operator
decides on every saved row without verified router authorship before it enters the
protected log. A reinserted row counts as protected-log history, and the
`recorded_by` of a `carried` row names its importer. Save the highest decision
number ever issued and the highest `decision_imports.next_id`. For a backup
from before migration 31, start the Keeper on `log` with writers paused and use
the protected migration GO to authorize and apply migration 31 before importing.
After the restore and before writers resume, have the router run
`plangraph decision import --data-repo DIR --commit SHA --next N --apply`, with
`N` above both values. `SHA` is the protected main commit whose log holds every
restored ledger row and every kept saved row. Check that the receipt's `next_id`
is at least `N`. The Keeper and all clients switch the decision source together.
Keep regular decision writers paused while recovering GO approvals that still
require native router provenance. For each recovered approval with imported
provenance, the authenticated router must revalidate the current PR,
head and required evidence and record a new native `kind = "go"` row. Withdraw
or supersede the recovered row through the normal decision procedure if it
already binds the same finished GO. Verify the active replacement before
resuming writers or relying on the approval.
