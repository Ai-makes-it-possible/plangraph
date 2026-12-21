# LE-CLAUDE-CONDUCTOR-SESSIONS-START-GPT-RUNS-AND-WAIT

- plan_source. Supplied keeper digest for `plangraph:LE-CLAUDE-CONDUCTOR-SESSIONS-START-GPT-RUNS-AND-WAIT`.
- base commit. `38e38aaee`.
- card SHA-256. cbb073d816a3260e777e77f872052bf86ede8d42cad31a6213b62a1a7c3b5b7f
- tree SHA-256. 017ad7eb810ee51de86ba14875d5fea1607215f27bbe3186a9a494c5d51c13a8
- evidence_after_deploy. Record one full fleet day of starts, acknowledged fix resumes, waits and polls by parent session. Show positive fix resumes, apply the approved baseline-derived bound and cite any resulting alert.

## Objective

Make Claude fix rounds reuse the admitted GPT writer session and expose per-parent conductor activity.

## Decision sources

D-7020 and rule 3.104 require fix rounds to resume their writer and disallow Claude conductors waiting on GPT. Authorize by the Keeper identity checked when admitting the run and persisted as `keeper_parent_principal` (`src/plangraph/spawner/overflow.py:973` and `rust/pg-spawnd/src/native_writer_scope.rs:63`). For a run-bound caller, resolve its authenticated `run:<run_id>` principal to the owned admitted run record and use that record's session and model family (`src/plangraph/keeper/auth.py:57`, `src/plangraph/keeper/store_read.py::whoami`). For ordinary principals, require a daemon-owned association created when the parent is admitted. The same-UID transport or a shared principal alone cannot prove an individual session. Treat the display string from `--parent` (`rust/pg-spawnd/src/session/external_run.rs:169`) as metadata. Resume's existing host and prior writer-session checks (`rust/pg-spawnd/src/native_writer_remote_resume.rs::Request::check`) are independent of caller authentication.

Use a runtime implement spawn card field `conductor_exception` with a D-id and a nonblank reason. Validate it in `rust/pg-spawnd/src/spawn.rs::validate`. Require the protected decision to name the authenticated parent and exact item scope, and store its decision ID and reason on the admitted run. This is a runtime launch-card extension, outside the Keeper planning-card schema.

Open question. Which sample defines the alert threshold? Default: measure a representative fleet day with command and parent attribution, then have routing approve the threshold. Alternative: replay a comparable recorded baseline with equivalent coverage. Until approval, collect counters and leave the alert disabled.

## State and ownership

The run-owning daemon serializes reservations by authenticated principal, session binding and exact active item keys. Derive the binding at the trusted launcher or Keeper adapter and verify it again after forwarding. Unknown caller sessions, invalid/missing exception proofs and inconsistent ownership cannot inherit another parent's counters or override. Count all authorized invocations at the serving owner and deduplicate retries by request ID. Track acknowledged resumes separately from rejected requests. A readable legacy record without verified identity can display counters as unattributed and cannot authorize a duplicate-spawn exception.

## Call paths

Apply the gate at native implement admission after trusted identity resolution and before allocating a second writer. Route CLI, MCP and forwarded authorizations through the same gate. Intercept installed implement spawn/resume in the Rust dispatcher before its compatibility handoff, preserving other verbs and nonadmitted legacy status reads. Verify the Keeper parent with the authenticated adapter identity lookup before allowing a typed writer launch or recording a resume; the display stanza is diagnostic only. Legacy launches with no verified binding use the unchanged route without an affirmative conductor admission receipt. They cannot bypass a previously verified active binding on the same admitted scope. A live resumable record for that parent and exact scope returns the resume hint. Allow the verified exception through the Rust spawn validator. Count wait and status/result/ps serves at the owner, then return the normal replies. Guard the final forwarded resume at the admitted owner and count only a successful acknowledgement. Update the skills to read the completion status once and let the delegated run own review and checks.

## Reuse

Reuse the authenticated parent field at `rust/pg-spawnd/src/native_writer_scope.rs:63`, `rust/pg-spawnd/src/native_writer_remote_resume.rs::launch`, `rust/pg-spawnd/src/tools.rs::dispatch` and `rust/pg-spawnd/src/runs.rs::wait`. The trusted path accepts no caller-provided display name as identity.

## Tests

- E1 · new · `rust/pg-spawnd/tests/conductor_admission.rs` · `repeat_writer_spawn_requires_the_authenticated_parent_to_resume`. Drive CLI and MCP admission and the forwarded owner. Verify same-scope refusal, valid and malformed exceptions, and that a forged parent display value or another principal cannot consume the original binding.
- B1 · new · `rust/pg-spawnd/tests/conductor_activity.rs` · `conductor_counters_are_durable_and_alert_once_per_window`. Serve status/result/ps and wait through owner fixtures. Verify restart, rejected resume, acknowledged resume, threshold suppression, and no double-count on forwarded retry.

## Non-goals

Keep the current review-family policy, writer admission priorities, completion wait primitives and status record authority.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

The native work assumes the admitted parent and item keys are available through the Rust spawn and forwarded resume paths. Reuse the existing native run ownership protocol. If a compatibility entry still drops those fields, resolve its Rust cutover before enforcing the gate there.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
