# DECISIONS-INDEX

- plan_source. `plangraph:DECISIONS-INDEX`, D-5080, D-5112, D-6863, D-6867. SHA-256 66b1e9eabb869b271c31de715752e4a27224e91af59ba9ef8e9f79e4ab568f5e (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 8ecbc4f4302706973ebf6be0637f93ef21ffd782907b1f6f1ffcd2d640682819
- tree SHA-256. 17228227975c930bb167d6176e501ced19d297cf54c1f50b48645db4274c2cfc
- evidence_after_deploy. `router/decisions-index.tsv` is on `main` of the data repository, its workflow runs `plangraph decisions index --check` green, and routing has read the output of `--review` once.

## Dispatch prerequisites

- Held at dispatch false

## Objective

`plangraph decisions index (--write | --check | --review) [--data-repo DIR]` builds `router/decisions-index.tsv` with one row per D-id of `router/docs/decisions-log.md`. `--data-repo` defaults to `PLANGRAPH_DATA_REPO`, else `PG_DATA_DIR`.

Already on `main`: the reader of pinned operator turns (`operator_turns.rs`, `docs/operator-turns-v1.md`), which this builder must use. A first parser exists on the unmerged branch `lane/ctx-decisions-index-1` (commit `aa1b55ed2`, `rust/pg-ctx/src/decidx.rs` and its test): take its cell splitting, supersede wording and tests; do not merge the branch.

## Decision sources

- Decided: the columns are `d_id`, `kind`, `status`, `date`, `location`, `text_hash`, in this order, sorted by number, LF. `kind` stays second because `pg-policy` reads the first two columns.
- Decided: a data row is a line starting `| D-N |` outside code fences; cells split at unescaped `|`. `text_hash` is the SHA-256 of the cells after the id, each with whitespace collapsed, joined by ` | `.
- Decided (D-6863 over the older wording of the item): `kind` is `operator` only when the decision cell cites exactly the pinned turns that `operator_turns` holds for that D-id. Else `router` when the `by` cell holds the word `router` or starts with `routing-`; else `operator-text` when the decision cell starts with `OPERATOR` or the `by` cell is `operator`; else `mechanical`. Only `operator` passes the seat exception, so text alone cannot grant it.
- Decided: `status`, first match: `superseded_by D-M` from `withdrawn_by` of the turns or from withdraw, supersede or lift wording (both active and passive); `unknown` for unresolved or conflicting wording, a row that does not have five cells, or an id on two lines; `in_force R` when `router/DECISIONS.md` cites the id, R being the nearest preceding rule number `N.N` at the start of a list item or heading, comma-joined when several, `DECISIONS.md` when there is none; else `history`.
- Decided: `location` is `commit:path:line` of the commit that first added the current row text (first parent), and `date` is that commit's UTC date. A row not yet in a commit has `pending` and `unknown`.
- Decided: a D-id in the committed index that left the log (archived) keeps its row unchanged.
- Decided: `--check` exits 1 and names each row that is missing, extra, different in `kind`, `status` or `text_hash`, or whose `location` is neither `pending` nor a line holding that row. `--review` prints the rows with a supersede edge, with `unknown`, and with an operator kind and `history`.
- Decided: any problem reported by the turns reader stops all three modes with its lines. A missing turns table means no pinned turns.

## State and ownership

- The log, the turns and `DECISIONS.md` are the record; the index is generated output. `--write` replaces only the index, atomically. `decisions_index` owns the row form.

## Call paths

- E1. `main.rs` dispatches `decisions index` to `decisions_index::run(args)`: read the three inputs and the old index, take date and location from `git log --first-parent -p` of the log, then write, check or print.

## Reuse

- `operator_turns::{load, citation, cited_refs, live_lifts}`, `land::finish_row::DECISIONS_LOG`, `land::git`, `atomic::write`.

## Open points

- O1. Which rows written before pins count as the operator's? The older `resume-digest` rule lives in the data repository and is not readable here. Options: (a) none, they get `operator-text` until routing pins them; (b) the text rule above counts as `operator`. Default (a).

## Live step

In the data repository: add a workflow step that runs `--check` on every pull request and push with full history, run `--write` once, and let routing read `--review`.

## Non-goals

- Changing the decision log, the turns format or its CI rules.
- A workflow file in this repository.
- Context selection (CONTEXT-RESOLVER).

## Tests

In `rust/plangraph-cli/src/decisions_index_tests.rs`, with a real Git repository of synthetic rows. All fail today, because the module does not exist.

- X1. E1, changed. cargo target plangraph-cli::decisions_index::tests::every_row_gets_date_kind_status_and_location. Asserts B1's columns for each kind and status.
- X2. E1, changed. cargo target plangraph-cli::decisions_index::tests::operator_needs_the_cited_pinned_turns. Asserts B2's cases: cited and pinned, pin without citation, text only.
- X3. E1, changed. cargo target plangraph-cli::decisions_index::tests::check_names_a_missing_or_stale_row. Asserts B3's exit and names.
- X4. E1, changed. cargo target plangraph-cli::decisions_index::tests::a_new_uncommitted_row_is_pending_and_passes_check. Asserts B4's result before and after the commit.
- X5. E1, changed. cargo target plangraph-cli::decisions_index::tests::an_archived_row_keeps_its_location. Asserts B5's unchanged row.

## Acceptance

Command for X1 to X5: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- decisions_index`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Each D-id has one row with date, kind, status, location and hash. | X1 |
| B2 | E1 | Operator origin is given only for cited pinned turns. | X2 |
| B3 | E1 | A stale or missing row fails the check. | X3 |
| B4 | E1 | A new row can be committed with its index line. | X4 |
| B5 | E1 | An archived row stays. | X5 |
| B6 | E1 | The data repository's main carries the index and checks it. | judged: needs the private repository / a green check run on main / the workflow run and `--check` |
