# SPEC-BATCH-REFUSES-KEY-WITH-A-SPEC-ON-MAIN-OR-IN-AN-OPEN-PR

- plan_source. Supplied item contract in BRIEF.md. SHA-256 d4d11d137f92c3949a56a99b66d5ad7c96bc1b0368f0d5023a0cb8455f8f01fc
- base commit. a2ceb4fb41e93af97bc22632ebc3dff3ffca093e
- card SHA-256. cfcbf05902b2458f11f03636149b573200ceb308e0eabcfdb1da3224aa87bc00
- tree SHA-256. 6c3e1ea5ee5eff0d47dd2210c45209791a36ae9eddbf891368e68704cf6e601a
- evidence_after_deploy. Record the installed command revision and a caller rehearsal that reports a main-path refusal, an open-PR refusal and a clear batch, with zero writer starts for either refusal.

## Objective

Refuse a spec batch before writer launch if any candidate already has its Markdown spec on the remote-tracking main branch or in an open pull request.

## Decision sources

- D1. The supplied item makes the exact repository-relative `docs/specs/<KEY>.md` the collision key. Validate all arguments before I/O with the existing stem grammar. Accept bare IDs and qualified Plangraph keys, normalizing to the same path. Reject invalid or foreign keys. Check the configured origin repository and its pinned `refs/remotes/origin/main` tree. A tracked path occupies the slot even if the worktree deletes it. Local drafts, other extensions and neighboring names do not occupy it. The existing one-item producer is `rust/plangraph-cli/src/spec/start.rs`, routed at `rust/plangraph-cli/src/spec/mod.rs:14`.
- D2. Use GitHub's open pull list for the same repository, across target branches and including drafts and forks, and the changed-file list for each PR number. Compare complete paths, including the previous filename of a rename and the filename of a deletion. The files API caps results at 3,000. An absence needs a complete file list, so treat a capped or inconsistent response as unavailable. [GitHub pull request files](https://docs.github.com/en/rest/pulls/pulls#list-pull-requests-files)
- D3. The launch owner supplies a current remote-tracking main ref through its existing refresh step. Resolve it once, and distinguish a missing spec from a missing or unreadable ref or tree. Missing evidence from Git or GitHub blocks launch with the failed stage named. A main-tree match is sufficient to refuse without a forge read. Read each needed forge list once per invocation and report the matched path and PR number without forwarding raw subprocess errors.
- D4. The supplied interim attended kit check is replaced by the Rust result at caller cutover. The one-item start command from SPEC-FILLED-FROM-ITS-PLAN-FILE-ENTRY-BY-CODE keeps its repair behavior. The approved implementation-packet launch in `docs/specs/LAUNCH-PATHS-CONSUME-THE-APPROVED-SPEC-PACKET.md` applies after a spec exists and retains its approval checks.

## State and ownership

Selection owns one short-lived observation. It writes no refs, files, claims or reservations. Any refusal leaves the whole launch unstarted. A caller that retries takes a fresh observation immediately before launch. Two batches can still observe the same vacant slot before either publishes a PR. The observation carries no reservation across that interval.

## Call paths

- E1. Default interface pending Q1 is `plangraph spec batch check KEY...`. Extend the dispatcher at `rust/plangraph-cli/src/spec/mod.rs:12` and place the check in the new sibling `batch.rs`. Exit zero only if all keys pass. Report each conflicting key with its main path or an open PR number. Use the existing spec usage and failure conventions.
- E2. The supplied brief identifies `mkspecbatch.sh` as the attended launcher. Tracked code at the base provides the `spec start` and `spec render` interfaces but has no tracked spec-batch launcher. The repo-side handoff is the invocation contract in `docs/spec-tools.md`. The attended kit owner must resolve Q2 and wire the real launch entry points before completion. Pass the full proposed key list after main refresh and before creating the writer checkout or starting a seat. Abort on nonzero and surface the diagnostic. Recheck on each retry that starts a writer.

## Reuse

- R1. Serves B1, B2, B3, B4. The same-crate sibling can call the parent helpers at `rust/plangraph-cli/src/spec/mod.rs:95` and `rust/plangraph-cli/src/spec/mod.rs:104`. Use the origin resolver at `rust/plangraph-cli/src/ci_watch/open_heads.rs:37` and the crate-visible GitHub transport in `rust/plangraph-cli/src/ci_watch/github.rs:6` and `rust/plangraph-cli/src/ci_watch/github.rs:116`. The CI open-head collector at `rust/plangraph-cli/src/ci_watch/open_heads.rs:45` filters to main and drops CI probes, so the batch check uses the unfiltered paging interface.

## Tests

- X1. E1, changed. cargo target spec_tools::batch_check_refuses_main_spec. Asserts B1's path refusal with a real temporary Git tree and a dirty worktree that lacks that file. File `rust/plangraph-cli/tests/spec_tools.rs`.
- X2. E1, changed. cargo target spec_tools::batch_check_refuses_open_pr_spec. Asserts B2's PR number and exact path using a forge fixture with multiple pages, a draft targeting another branch, and a rename away from the spec path. File `rust/plangraph-cli/tests/spec_tools.rs`.
- X3. E1, changed. cargo target spec_tools::batch_check_accepts_clear_keys. Asserts B3's zero exit when two keys are clear even though other paths, a card file and local untracked specs exist. File `rust/plangraph-cli/tests/spec_tools.rs`.
- X4. E1, changed. cargo target spec_tools::batch_check_refuses_incomplete_evidence. Asserts B4's named failure for missing ref, failed page or truncated file list and checks invalid input before forge access. File `rust/plangraph-cli/tests/spec_tools.rs`.

Drive the actual CLI with temporary Git refs and a controlled GitHub transport. The four assertions fail against the base dispatcher, which offers no batch verb.

## Non-goals

The write set covers selection and its command contract. Keeper claim policy, the implementation-packet gate, GitHub workflow files and repository-wide reservation mechanisms stay outside this item.

## Acceptance

| ID | Entry | Observable | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A spec in the remote-tracking main tree refuses with its path. | X1 |
| B2 | E1 | An open PR touching a candidate Markdown spec refuses with its number and path. | X2 |
| B3 | E1 | All clear keys pass. | X3 |
| B4 | E1 | Missing evidence prevents acceptance. | X4 |
| B5 | E2 | Every active spec-batch launch door calls the Rust check before starting a writer. | judged: launch owner is outside this checkout / each identified door refuses before checkout or seat creation and allows the clean batch / exact caller paths and a rehearsal trace with starts counted |

Run the card selector from the repo root. B5 requires the external caller evidence as well.

## Open questions

- Q1. Which CLI verb should the kit call? Default `spec batch check` with all-or-nothing exit status. Option `spec batch select` with the same refusal semantics and an explicit selected-key output.
- Q2. Where should launcher adoption land? Default the owner of the attended kit updates its current launcher and identifies any delegated or retry doors. Option move the spec-batch launch door into this repository in a separately scoped change, then retire the kit's direct door. Record the exact external path and caller evidence before marking B5 complete.
