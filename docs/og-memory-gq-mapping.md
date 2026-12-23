# Applied memory GQ mapping
D-4743 approves option (a) in [the contract](og-memory-contract.md), O1–O4; D-4745 requests this mapping. **Approved and applied.** The schema is
`rust/og-memory/tests/fixtures/memory-v1-approved.pg` and OG-MEM-SCHEMA-APPLY has applied it to the shared `plangraph` graph; writes are live through `og-memory`. (History: D-3895's live-write freeze held until that apply.) Existing types and hub edges remain unchanged. This mapping writes only the authoritative companions, not legacy fact/hub projections; those cannot encode cross-project identity.
## Wiring scope
OG-MEM-IO-WIRING implemented this against mock/fixture transports; OG-MEM-SCHEMA-APPLY then applied the schema and lifted D-3895's freeze, so the live path writes these companions. No caller interpolates identifiers or literals.
## Remember/update publication
Read the complete project snapshot of both companions, pinned as in O5. Validate all fields and decode canonical `relationsJson` as the ordered array
of `{edge, target_slug}` pairs, preserving duplicates. Missing nullable V1 metadata is an error, not synthetic provenance, except on a row without saved state ("Unfinished writes" below). Validate kind against the four allowed kinds. Bind caller values, never interpolate identifiers or literals.
Compare complete envelopes, including source, actor and relations: equality with verified saved state skips both writes. Changed envelopes use the same composite key; `insert` is the keyed upsert, with no separate update keyword.
Dispatch this named GQ block through mutate, not query:
```gq
query rememberMemory($project: String, $kind: String, $slug: String,
                     $content: String, $version: I32, $sourceType: String,
                     $sourcePath: String, $sourceHash: String, $actor: String,
                     $relationsJson: String) {
  insert MemoryRecord {
    project: $project, kind: $kind, slug: $slug, content: $content,
    version: $version, sourceType: $sourceType, sourcePath: $sourcePath,
    sourceHash: $sourceHash, actor: $actor, relationsJson: $relationsJson
  }
}
```
Use `ifGraphCommit = Snapshot.graph_commit` from the preceding pinned read
(HTTP `Omnigraph-If-Graph-Commit` on `/mutate/if-graph-commit`). This is a request
precondition, not a GQ parameter. It applies even to first insertion.
Capture the exact successful `commit` object as the publication receipt;
`commit: null` and affected counts are not receipts. Never guess a future ID.
The one exception is an identical insert, under "Unfinished writes" below.
## Conditional saved-state follow-up
After publication, read back at the publication commit and verify the exact
MemoryRecord. Serialize that publication receipt losslessly into `$receiptJson`,
adding `fact_version` and `content_hash` of the record it published;
bind the validated per-fact superseded flag (false for a newly saved fact),
never derive it from Decision.status or Supersedes. Then dispatch:
```gq
query saveMemoryState($project: String, $kind: String, $slug: String,
                      $receiptJson: String, $superseded: Bool) {
  insert MemorySavedState {
    project: $project, kind: $kind, slug: $slug,
    receiptJson: $receiptJson, superseded: $superseded
  }
}
```
Use `ifGraphCommit` from that verified read (the publication commit). The
follow-up's own commit is not the stored publication receipt: storing it would
require an infinite receipt chain. Read back both records at the follow-up
commit and verify envelope, receipt and flag before returning `Saved`.
A 412 has no effects: re-read a complete pinned snapshot, recompute equality
and update, and use its new commit; never drop the precondition or replay the
old token. Respect the existing three-attempt save bound. If the publication
still matches and its receipt is known, retry only the conditional state write;
if another writer changed it, do not attach the old receipt to the new record.
Missing or stale state is incomplete, not a successful durable round trip.
Lost/malformed responses are `Unknown`; reconcile by readback, not blind replay.
If the publication receipt cannot be recovered and verified, fail closed as
`Unverified` until an identical retry finishes it; do not fabricate it or claim rollback.
O6 forbids atomic delete plus insert. Neither block deletes: keyed replacement
preserves identity and replaces the full scalar relation vector without edge
delete/reinsert. The follow-up state write handles publication of the receipt
only after the record commit; the two commits are explicitly **not atomic**.
Interrupted publication requires reconciliation before returning saved state.
Legacy hub-edge replacement is outside this mapping, not an assumed atomic
side effect. Recall must join companions by all three key fields and reject
incomplete/unreconciled pairs rather than returning legacy projections as V1.
## Unfinished writes and failure reasons
A record without its `MemorySavedState`, or whose stored receipt names another
`fact_version` or `content_hash`, is an unfinished write (the state write got a
412 or its answer was lost). `content_hash` covers everything a reader sees of
the record: kind, content, actor, source and relations. A receipt of an earlier
release names neither, so it confirms nothing: its record is unfinished until the
same fact is remembered again, and its superseded flag stands. Before such a
history record is used again with other content, one state write binds its flag
to the old content, so that a failed write cannot leave the flag on the new
record. There is no migration step; the first scan after the upgrade reads every
memory file again, which confirms this host's file facts. Recall and the
outage copy do not show an unfinished record and return every other fact. Every
write still sees it with its owner and content:
an import by another actor than its non-empty one is `AwaitingUnfinishedRecord`, looked at again on
every scan without using a retry, and other content at its key first keeps it
as history, as for a saved fact. A row without state that also lacks a nullable
V1 column is unfinished too. Such a row is read and never written over: a write
whose record or revision copy would land on it ends with
`Refused(UnsupportedVersion)` before anything is written, a dry run included. No
import waits for its writer. An identical remember finishes
it. If that insert answers `commit: null` and the record reads back unchanged,
the state is written with the commit it was read at as `graph_commit_id`,
`created_at` and `graph_manifest_version` 0 and `record_unchanged: true`. A receipt
that the state already holds is kept only when the record read at the commit it
names is the same (a restore).
A state without a record, a duplicate row or an unreadable saved record still
fails the whole project read. One HTTP answer is bounded at 64 MiB, the bound of
the outage copy.
A reason in the sync manifest is the error, then the failed step and the class of
the server's answer, for example `Unverified (write-record: http-403, read-back:
fact absent)`. Steps: `read-head`, `read-records`, `read-states`, `decode`,
`write-record`, `verify-record`, `write-state`, `verify-saved`, `write-flag`,
`verify-flag`, `read-back`, `archive`. Classes: `http-<status>`, `timeout`,
`unreachable`, `no-answer`, `too-large`, `not-json`, `incomplete-answer`,
`other-commit`, `commit-null`, `no-receipt`, or what `decode` and the read-back
found. A reason never holds a server message or a stored value.
## Supersede and history
A remember whose project and slug match a current fact with other content
supersedes it; `og-memory` never deletes. Same kind: the earlier version is
copied to the revision slug `<slug prefix>-rev-<8 letters a-p>` (sha256 of
project, kind, slug, content and source hash, at most 39 characters so redaction
keeps it) with every other field unchanged, through the two blocks above; the
copy's receipt carries `revision_of` (project, kind, slug and version of the
original). A released version left the key out of that hash: a copy under the old
name is looked up once before a new one is written, then a third conditional `saveMemoryState` sets
`superseded: true` on the copy with its own saved receipt, then the original
identity is upserted. Changed kind: the earlier record keeps its identity and its
state is flagged superseded; for an unfinished record that flag is its only state
write, with `record_unchanged: true` at the commit it was read at. Every step reads back; an interrupted run repeats
without duplicates. Each of these writes carries the graph commit of the reading
it was decided on, the owner check of an import included; after a write or a
412 the decision starts again from a fresh reading, at most three times on 412,
then `Conflict`. The state half of one publication is not replayed. A revision
copy is flagged before anything else is decided; a call that cannot flag it fails
with `UnflaggedCopy`, the copy's slug and the cause. A copy that a stopped run
left unflagged is looked for at its computed slug, before a remember or an import
accepts the key as it is. It is flagged only when its receipt names that key;
otherwise the call writes nothing and fails with `UnprovenCopy` and both slugs,
until the key that owns the record has settled it. An import dry run takes the
same decision and leaves out the write. Recall
returns current facts; `--history true` adds the
superseded ones. Code: `rust/og-memory/src/supersede.rs`.
## Claude auto-memory import and scan
`og-memory import` and the scheduled `og-memory sync` map one memory file to one
envelope: `user` Preference, `feedback` Rule, `project` Decision, `reference`
Convention (Component is not a V1 kind); slug from the file name; the whole file
as content; source type `claude-auto-memory`, path `<Claude project dir>:<file>`
(the colon keeps redaction from reading dir and name as one token), hash = sha256
of the bytes as 64 letters a-p (hex digits would be refused as a secret); actor
`claude-auto-memory@<host>`. Project = the launch directory recorded in the
directory's transcripts (`global` for the home directory). Same slug and hash is a
duplicate; changed content from the same actor supersedes; from another actor it
is retained-blocked `ConflictingSource`, or `AwaitingUnfinishedRecord` while
that actor's record has no saved state. The scan checkpoints a file only after a
verified or duplicate outcome, takes the entry off disk before it imports the
file again, and is off until `og-memory sync-enable`. `checkpoint.json` carries
`format` 2; entries of the released bare map count as not seen. A released binary
cannot read this form: remove the file when going back.
Code: `rust/og-memory/src/{memory_file,claude_dir,import,sync}.rs`.
