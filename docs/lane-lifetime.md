# Branch and probe pull request lifetime

`plangraph lane-cleanup` (code: `rust/plangraph-cli/src/land/lane_cleanup.rs`, `lane_scope.rs`,
`lane_proof.rs`, `lane_probe.rs`, `lane_gate.rs`, `app_token.rs`; the delete door:
`rust/worker-core/src/lane_delete.rs`) gives every remote branch and every recorded CI probe pull
request an end of life. Daily run: `deploy/systemd/pg-lane-cleanup.{service,timer}`.
The timer uses `lane-cleanup --close-probes` to close proven ended probes before
checking branches for open PRs. It uses the repository identity verified against
the delete remote. A refused probe close keeps its nonzero result while the
branch sweep still checks and deletes independently eligible branches. A
train's frozen `--refs` scope (lane refs only) runs branch cleanup only.

The dry run is the default. It prints one line per branch (`branch <ref> <tip> <class>
kept|would-delete (<reason>)`), a `classes` line with the count of every class and the `reconcile`
line. Only `--apply` deletes, at most `lane_cleanup.max_deletes` branches per run (default 50,
[site config](site-config.md)); the rest are reported and taken by a later run.

## Classes

Never deleted: `main`, `alpha`, `beta`, `gh-readonly-queue/**`, any path component
`plangraph-md-sync` or `live-*`, the site config's `lane_cleanup.protected_branches` (exact names,
or `name/**`), and the evidence branches `ci-evidence/*` and `land-proof/*`.

| Class | Branches | Proof (against a `main` fetched in the same run, for the exact head SHA) | Action |
| --- | --- | --- | --- |
| merged | all | head is an ancestor of main; outside `lane/*` a head committed less than 72 hours ago also needs a pull request | delete |
| pr-merged | all | a pull request of this repository (not a fork) into `main` is merged and its last commit is still the head | delete |
| in main | `lane/*` | `git merge-tree --write-tree main head` is clean and yields main's own tree: merging the head changes nothing (whitespace exact, merge commits covered; patch ids are not used because they ignore whitespace) | delete |
| superseded | `lane/*` | a replacement record (below) whose two refs still sit at the recorded SHAs on the remote, same lane stem, later round, and the old head is an ancestor of the new head or adds nothing to the new head or to main | delete |
| stale | `lane/*` | older than `--stale-days` (3) and none of the above | report only |
| live | `lane/*` | everything else | keep |
| unmerged | others | nothing shows it finished | keep |
| protected, evidence, unproven | all | a name above, or a head that could not be judged | keep |

Kept even when eligible: a claim of the keeper claims reader (`branches`, which include the `branch`, `publish_ref` and `pushed` ref a local run record names, plus the branch of any local
worktree under a claimed `path`), a local checkout, a ref held in `<state>/lane-holds.txt` (see below), an open pull
request that has the branch as head **or base** (read for that ref again right before the push), and any run where
the claims reader, the PR read or the repository binding is unresolved. The claims reader reads the spawner's run records under `--run-state` (default `PG_SWEEP_STATE`, then
`$HOME/.local/state/plangraph`), never the cleanup's own `--state`. When the claims reader reports
`unbound_runs` (active runs of other hosts have no local record naming their publish ref) only the merged
class is deleted. The pull request history behind `pr-merged` and the 72-hour rule is one
`gh pr list --state all` read per run (forks' pull requests left out); when it fails or is
truncated, every branch that needs it is kept. The run ends with one `reconcile heads=… eligible=… protected=… deleted=… absent=…
moved=… refused=… stale_report_only=… deferred=… remaining=…` line.

Repository binding (`rust/worker-core/src/lane_repo.rs`, used by the delete door itself, so the verb
and `pg-worktree-sweep --delete-remote` share it): every fetch URL and every push URL of the remote
(`pushurl` and `insteadOf` applied; a named push can reach several) must reduce to one host and
full hosted path, or for a local path to one canonical directory (two mirrors with the same
`owner/repo` tail are two repositories); a non-default port is part of a hosted identity (one host and path
on two ports are two endpoints; a scheme's own default port is dropped); the open-PR reads use `gh --repo HOST/OWNER/NAME` of that identity; the verb also
compares it with `--gh-host`/`--gh-repo` (default host `github.com`; `--gh-host local` is for offline
fixtures); the sweeper additionally requires the delete remote to be the repository of `origin`, whose
`main` it judges containment by.

## Replacement and probe records (producers)

- `plangraph lane-cleanup record-replacement --batch-key K --old REF:SHA --new REF:SHA --gh-repo R`
  checks the repository, both refs on the remote, a later round of one stem and the preservation proof,
  then appends `<state>/lane-replacements.jsonl`. A higher `-rN` alone never deletes.
- `plangraph lane-cleanup record-probe --gh-repo R --pr N --head SHA --run-id ID` appends
  `<state>/probe-prs.jsonl`; `close-probes` closes a PR only when its record exists, the PR is open at the
  recorded head and the run (same head) is `completed`; the run is read first and the PR head last, twice, the second time right before the close.
  Ordinary drafts have no record. No code of this repository creates probe PRs, so the caller of
  `record-probe` is whatever creates them; follow-up slice: wire both record producers.

## The land App token

`--apply` against a hosted remote authenticates as the land App, or does nothing and says what is
missing. It needs `PLANGRAPH_LAND_APP_ID` and the App's private key file, `land_app.key_file` in the
[site config](site-config.md) (default `~/.config/plangraph/land-app.pem`). The file must be a
regular file (no symbolic link), owned by the user, with no permission for group or others. The run
signs an RS256 App token (issued 60 seconds back, 9 minutes), looks up the installation unless
`land_app.installation_id` names it, and asks for an installation token limited to this one
repository with `contents: write`, `pull_requests: read` and `metadata: read`. The token stays in
memory, is renewed once it is within a minute of its end, and reaches only the Git commands that talk
to the delete remote (and the hook those start): in their environment, read by an inline credential
helper. It is never an argument, a file or part of a message. The remote's URLs must therefore be
`https` without embedded credentials. Pull request reads use the host's `gh` login. A dry run needs
no App and reads with the host's own credentials.

## Authority (rollout prerequisite)

The delete is a push to `PG_LANE_DELETE_REMOTE`. Before `--apply` is enabled the operator must:
1. create the GitHub App, install it on this one repository with `Contents: write`,
   `Pull requests: read` and `Metadata: read`, and put its private key on the host (mode 0600);
2. add the deletion ruleset (`Settings > Rules > Rulesets`): target **all branches**, enforcement
   `active`, `Restrict deletions` on, bypass list: this App only; the `main` rules stay unchanged.
   Then test that the merge queue can still remove its own `gh-readonly-queue/**` branches; if it
   cannot, exclude `gh-readonly-queue/**` from the ruleset's targets. Record the installation id and
   the ruleset id and name in the rollout record;
3. give the host an `https` remote for the App and mark it:
   `git config remote.<name>.plangraph-lane-delete app`;
4. create `~/.config/plangraph/lane-cleanup.env` from `deploy/systemd/lane-cleanup.env.example`, then
   `systemctl --user enable --now pg-lane-cleanup.timer` and record `systemctl --user list-timers
   pg-lane-cleanup.timer` as the activation evidence;
5. run `plangraph lane-cleanup ...` without `--apply` and read the dry run, then once with `--apply`,
   and keep its `reconcile` line and `git ls-remote --heads origin | wc -l` as the first-run evidence.

The repository's `tools/hooks/pre-push` runs on this push (no `core.hooksPath` override) and asks
`plangraph lane-cleanup delete-gate REMOTE REF SHA`, which refuses a delete unless the branch may be
deleted at all, the remote carries the mark, the file in `PLANGRAPH_LANE_DELETE_RECORD` holds the
exact ref and SHA, and `refs/plangraph/restore/<sha>` pins the commit. `pg-worktree-sweep
--delete-remote` uses the same door for `lane/*` refs.

## Restore and retry

Each delete first pins the commit as `refs/plangraph/restore/<sha>` and syncs a row to
`<state>/sweep/<ts>.tsv` (repo, `-`, ref, sha). Restore: `git push <remote> refs/plangraph/restore/<sha>:refs/heads/<name>`.
The push uses `--force-with-lease=<ref>:<sha>`. Outcomes: deleted and absent are done; moved
(the remote advanced) is kept and re-evaluated on the next run; refused (hook, ruleset, network) exits 3,
so a strict settlement step fails and resumes, and the daily timer retries. Holds: `land` publishes a hold (`refs/heads/<ref>` and the epoch seconds) for every part's lane ref
before the merge (`tools/merge_batch_plan.py::hold_lane_refs`, under a file lock), so no ref is eligible
for the daily run before writer-stop can use its hosted ref. Settlement releases the holds after the
lane cleanup ran with recorded writer-stop evidence (`release_lane_refs`); a hold that is never released
lapses after 14 days (`lane_guard.rs`). Writer-stop evidence is the recorded host verification with a
writer report for every host and no kept writer (`landing verify-hosts` records `writers` per host;
`null` means no inventory and counts as not established). Without it, and in the legacy landing (no host
verification at all), the lane refs are neither remote targets of the legacy sweeper nor given to the
verb, and `--delete-remote` is passed only together with identity-checked remote targets, so a fork's
checkout is swept locally only. Settlement checks each part's pull request first (`isCrossRepository` false and `headRefName` equal to the frozen ref, `tools/merge_batch_plan.py::same_repo_parts`) and only then lets the legacy sweeper's `--remote-target` and this verb see the exact frozen ref and SHA; a fork's ref reaches neither.
