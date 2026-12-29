# Branch and probe pull request lifetime

`plangraph lane-cleanup` (code: `rust/plangraph-cli/src/land/lane_cleanup.rs`, `lane_scope.rs`,
`lane_proof.rs`, `lane_order.rs`, `lane_remote.rs`, `lane_probe.rs`, `lane_gate.rs`, `app_token.rs`;
the delete door: `rust/worker-core/src/lane_delete.rs`) gives every remote branch and every recorded CI probe pull
request an end of life. Daily run: `deploy/systemd/pg-lane-cleanup.{service,timer}`.
The timer uses `lane-cleanup --close-probes` to close proven ended probes before
checking branches for open PRs. It uses the repository identity verified against
the delete remote. A refused probe close keeps its nonzero result while the
branch sweep still checks and deletes independently eligible branches. A
train's frozen `--refs` scope (lane refs only) runs branch cleanup only.

The dry run is the default. It prints one line per branch (`branch <ref> <tip> <class>
kept|would-delete (<reason>)`), a `classes` line with the count of each class that occurred and the
`reconcile` line. Only `--apply` deletes, at most `lane_cleanup.max_deletes` branches per run
(default 50, [site config](site-config.md)); the rest are reported and taken by a later run. A
branch whose last attempt did not delete it goes behind the untried ones
(`<state>/lane-attempts.json`, written before each attempt), so it cannot use up every run's limit.
An applying sweep reports the limit it used to [Settings](settings-page.md#load-reports).

## Classes

Never deleted: `main`, `alpha`, `beta`, `gh-readonly-queue/**`, any path component
`plangraph-md-sync` or `live-*`, the site config's `lane_cleanup.protected_branches` (exact names,
or `name/**`), and the evidence branches `ci-evidence/*` and `land-proof/*`.

| Class | Branches | Proof (against a `main` fetched in the same run, for the exact head SHA) | Action |
| --- | --- | --- | --- |
| merged | all | head is an ancestor of main; outside `lane/*` only once it was committed at least 72 hours ago | delete |
| pr-merged | all | a pull request of this repository (not a fork) into `main` is merged and its last commit is exactly the head; no other pull request of that branch name proves anything or shortens the 72 hours | delete |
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
class is deleted. The pull request history behind `pr-merged` is one `gh pr list --state all` read
per run (forks' pull requests left out); when it fails, every branch that needs it is kept. The open
pull requests are read page by page to the end; a read that does not finish, for the run or for one
branch right before its push, stops the run. The proofs read Git in a fixed form
(`--no-replace-objects`, `log.showSignature=false`, the commit date from the raw commit object); a
value that does not parse keeps the branch. A repository whose object format is not sha1 is refused
before anything is listed. A confirmed deletion is printed with its restore file before the retry
order is saved; when that save or the cleanup journal fails, the run ends with exit 2. Every run that
ends with exit 2 after a confirmed deletion names the cause, the deleted branches with their commits,
the restore record and the [way back](#restore-and-retry) in the first line of stderr. The run ends
with one
`reconcile heads=… eligible=… protected=… deleted=… absent=… moved=… refused=…
stale_report_only=… deferred=… remaining=…` line.

Repository binding (`rust/worker-core/src/lane_repo.rs`, used by the delete door itself, so the verb
and `pg-worktree-sweep --delete-remote` share it): every fetch URL and every push URL of the remote
(`pushurl` and `insteadOf` applied; a named push can reach several) must reduce to one host and
full hosted path, or for a local path to one canonical directory (two mirrors with the same
`owner/repo` tail are two repositories); a non-default port is part of a hosted identity (one host and path
on two ports are two endpoints; a scheme's own default port is dropped); the open-PR reads use `gh --repo HOST/OWNER/NAME` of that identity; the verb also
compares it with `--gh-host`/`--gh-repo` (default host `github.com`; `--gh-host local` is for offline
fixtures); the sweeper additionally requires the delete remote to be the repository of `origin`, whose
`main` it judges containment by.

## Merged work branches

`plangraph lane-cleanup ... --merged-branches` holds the branches outside `lane/*` to a stricter rule
than the table above. It is a dry run unless `--apply` is given. Such a branch is eligible only when
both hold:

- a merged pull request of that branch name, opened from this repository and not from a fork, has
  exactly the branch head, and
- the head is in the `main` fetched in the same run (the `merged` or `in main` class above).

A branch at the tip of `main` without a pull request, a branch that moved after its merge and a
branch the answer of GitHub does not name all stay. `main`, `master`, `alpha`, `beta`, `gh-pages`,
`release/*`, `gh-readonly-queue/*`, `live-*` and `plangraph-md-sync` names are never candidates, and
the claim, checkout, hold, unbound-run, open pull request (head or base) and protected project
rules of the lane sweep apply unchanged. `--apply` writes the same restore row, pins
`refs/plangraph/restore/<sha>` and pushes with a lease.

The protected and evidence names above stay kept, and the delete goes through the same door and
gate as every other (below). `pg-lane-cleanup.service` does not pass the flag.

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
missing. It needs `land_app.issuer` (the App id or client id) and the App's private key file,
`land_app.key_file`, both in the [site config](site-config.md) (key default
`~/.config/plangraph/land-app.pem`). `PLANGRAPH_LAND_APP_ID` is another setting (the creator of
`land-auth` statuses) and plays no part here. The key file must be a regular file (no symbolic
link), owned by the user, with no permission for group or others.

`plangraph setup check --component land-app` applies the same check to the key file before
a landing needs it. It reads the file's metadata, not the key
([setup components](setup-components.md)).

The token belongs to one repository address. Every fetch and push URL of the remote must be the same
`https://HOST/OWNER/NAME` URL without credentials. The API is derived from that host
(`api.github.com` for github.com, `api.HOST` for `*.ghe.com`, else `https://HOST/api/v3`; a loopback
stand-in is spoken to in http); a `land_app.api_url` that says anything else refuses the run. The run
signs an RS256 App token (issued 60 seconds back, 9 minutes), looks up the installation unless
`land_app.installation_id` names it, and asks for an installation token limited to this repository
with `contents: write`, `pull_requests: read` and `metadata: read`.

The token stays in memory, is renewed once it is within a minute of its end, and reaches only the Git
commands that talk to the delete remote (and the hook those start), in their environment. An inline
credential helper answers for that one protocol, host and path only. For those commands other
credential helpers and `http.extraheader` values are cleared, also ones bound to the address,
redirects and submodule recursion are off and TLS verification is on. The token is never an argument,
a file or part of a message. Pull request reads use the host's `gh` login. A dry run needs no App and
reads with the host's own credentials.

## Authority (rollout prerequisite)

The delete is a push to `PG_LANE_DELETE_REMOTE`. The timer stays disabled (the deploy manifest does
not install it) until the dry run was read. The operator, in this order:
1. creates the GitHub App, installs it on this one repository with `Contents: write`,
   `Pull requests: read` and `Metadata: read`, puts its private key on the host (mode 0600) and sets
   `land_app.issuer`;
2. adds the deletion ruleset (`Settings > Rules > Rulesets`): target **all branches**, enforcement
   `active`, `Restrict deletions` on, bypass list: this App only; the `main` rules stay unchanged.
   Then tests that the merge queue can still remove its own `gh-readonly-queue/**` branches; if it
   cannot, excludes `gh-readonly-queue/**` from the ruleset's targets. Records the installation id and
   the ruleset id and name in the rollout record;
3. gives the host an `https` remote for the App and marks it:
   `git config remote.<name>.plangraph-lane-delete app`;
4. creates `~/.config/plangraph/lane-cleanup.env` from `deploy/systemd/lane-cleanup.env.example`;
5. runs `plangraph lane-cleanup ...` without `--apply` and reads the dry run;
6. runs it once with `--apply` and keeps its `reconcile` line and
   `git ls-remote --heads origin | wc -l` as the first-run evidence;
7. installs the two unit files, which the deploy manifest leaves out on purpose until the App exists:
   ```sh
   cp deploy/systemd/pg-lane-cleanup.service ~/.config/systemd/user/
   cp deploy/systemd/pg-lane-cleanup.timer ~/.config/systemd/user/
   systemctl --user daemon-reload
   ```
8. only then runs `systemctl --user enable --now pg-lane-cleanup.timer` and records
   `systemctl --user list-timers pg-lane-cleanup.timer` as the activation evidence.

Before the push the program itself checks that the branch may be deleted at all, that the remote
carries the mark, that the restore record holds the exact ref and SHA and that
`refs/plangraph/restore/<sha>` pins the commit. The repository's `tools/hooks/pre-push`, which runs on
this push (no `core.hooksPath` override), is the second door: `plangraph lane-cleanup delete-gate
REMOTE REF SHA` repeats those checks and the site's protected names. `pg-worktree-sweep
--delete-remote` uses the same door for `lane/*` refs.

## Restore and retry

Each delete first pins the commit as `refs/plangraph/restore/<sha>` and syncs a row to
`<state>/sweep/<ts>.tsv` (repo, `-`, ref, sha).

The way back by hand, from the checkout the sweep ran in (`--repo`), where the pin lives. Type each
value in as it is; `IFS= read -r` keeps a name with a quote or a space one word. In this order: the
App remote; the branch, for a lane ref without `lane/`; the commit, from the restore record; the path
of that checkout; a new directory, for a lane ref:
```sh
IFS= read -r remote
IFS= read -r name
IFS= read -r sha
IFS= read -r checkout
IFS= read -r dir
```

A checkout that uses the legacy hook directly (`core.hooksPath tools/hooks`, as CONTRIBUTING.md sets
it up) first installs the managed hooks with `commit-msg --install-managed "$checkout"`. A plangraph
checkout is a managed repository: a lane, batch or spec push there needs the protected policy that
only the managed `pre-push` prepares (`rust/pg-hook/src/pre_push.rs`), else it is refused.

Both pushes carry an empty lease for the branch, so they create it or do nothing: a branch that
somebody made again is not moved.
- an ordinary branch:
  `git push "--force-with-lease=refs/heads/$name:" "$remote" "refs/plangraph/restore/$sha:refs/heads/$name"`;
- a `lane/*` ref: with a green receipt of exactly that head in the same push, else the pre-push hook
  refuses it. Make the receipt anew: the remote still holds the old receipt ref, and a ref it already
  has is no part of a push. That ref takes no empty lease, because it is there; `--atomic` keeps it
  when the branch is refused.
  ```sh
  git worktree add --detach "$dir" "refs/plangraph/restore/$sha"
  (cd "$dir" && plangraph fast-checks --owned-worktree)
  receipt="$(plangraph fast-checks --receipt-ref "refs/heads/lane/$name")"
  git push --atomic "--force-with-lease=refs/heads/lane/$name:" "$remote" \
    "refs/plangraph/restore/$sha:refs/heads/lane/$name" "+refs/plangraph/receipts/$sha:$receipt"
  ```

The delete push uses `--force-with-lease=<ref>:<sha>`. Outcomes: deleted and absent are done; moved
(the remote advanced) is kept and re-evaluated on the next run; refused (hook, ruleset, network) exits 3,
so a strict settlement step fails and resumes. A sweep takes a held ref only once its hold is over.
Settlement runs its own sweep while its holds still stand (that sweep keeps them as
`held-for-settlement`) and releases them afterwards, so the next daily run judges each ref again
before it deletes it. To delete
them at once, run the sweep by hand after the settlement, with the settlement's `--state`:
`plangraph lane-cleanup --repo DIR --state DIR --gh-repo OWNER/NAME --remote REMOTE --claims-reader CMD
--refs "refs/heads/lane/$name:$sha" --apply`. Holds: `land` publishes a hold (`refs/heads/<ref>` and the epoch seconds) for every part's lane ref
before the merge (`tools/merge_batch_plan.py::hold_lane_refs`, under a file lock), so no ref is eligible
for the daily run before writer-stop can use its hosted ref. Settlement releases the holds after the
lane cleanup ran with recorded writer-stop evidence (`release_lane_refs`); a hold that is never released
lapses after 14 days (`lane_guard.rs`). Writer-stop evidence is the recorded host verification with a
writer report for every host and no kept writer (`landing verify-hosts` records `writers` per host;
`null` means no inventory and counts as not established). Without it, and in the legacy landing (no host
verification at all), the lane refs are neither remote targets of the legacy sweeper nor given to the
verb, and `--delete-remote` is passed only together with identity-checked remote targets, so a fork's
checkout is swept locally only. Settlement checks each part's pull request first (`isCrossRepository` false and `headRefName` equal to the frozen ref, `tools/merge_batch_plan.py::same_repo_parts`) and only then lets the legacy sweeper's `--remote-target` and this verb see the exact frozen ref and SHA; a fork's ref reaches neither.
