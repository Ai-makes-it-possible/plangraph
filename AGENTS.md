# plangraph: instructions for every agent

The intent is to have a full self-orchestrating system that is fast and efficient and can run on multiple hosts at the same time, doing automated load balancing, spawning, feeding, with an oversight agent and a web page that is the single point of contact with the full system. The main goal is to have one single intense planning session, which then is converted into a plan graph, and the agents then follow this graph, fix issues themselves, and continue until all items are done.

Every agent that works in this repository follows this file (CLAUDE.md imports it).
Skills live only in this repository, under `skills/`; the AutoOS repository holds none.
This file is the index of the skills: every skill directory is named here with the moment
to read it, and there is no separate index skill.

## Your role

Your brief or prompt names your role. Read the skill of that role before you act. When a
brief starts with a skill's text, that text is the skill: do not look for another copy.

- Batch writer (when a batch brief assigns implementation or repairs):
  `skills/batch-writer/SKILL.md`
- Implementer of one closed brief: `skills/implement/SKILL.md`
- Attended implementer (the operator talks to you directly and delegates plangraph work):
  `skills/attended-implementer/SKILL.md`
- Reviewer: `skills/review/SKILL.md`
- Researcher: `skills/research/SKILL.md`
- Orchestrator: `skills/unattended-orchestration/SKILL.md` with its cards (batch mode:
  `cards/batch.md`) and `skills/phase-batch-orchestration/SKILL.md`
- Planner: `skills/plangraph-planning/SKILL.md`
- Keeper item (create, extend, reopen or add an incident): `skills/keeper-item/SKILL.md`
- Spec writer (an item needs a spec, or a spec review came back): `skills/spec-creation/SKILL.md`
- Overseer (the attended planning session once a plan or a change of direction is
  accepted): `skills/plangraph-oversight/SKILL.md`

## Work modes

A writer gets its work in one of two modes. The first block of the brief says which, and
an orchestrator may run both side by side.

- Batch mode (the default): follow [phase-batch orchestration](skills/phase-batch-orchestration/SKILL.md) and the [batch writer](skills/batch-writer/SKILL.md).
- Single-task mode (work mode `piecewise`): the brief starts with the implement skill and
  holds one closed task. The writer implements it, runs its own review and reports.

### The order of every writer

Owner order of 1 January 2027, valid in both work modes and for hand-started writers: write,
own review, repair, then tests, then upload. This is the one statement of the rule; every
skill links here.

1. Write the whole item and commit it. Only single tests of your own new code may run while you write.
2. Start the review of exactly that head yourself: a reviewer of another model family than
   every writer of the commits (`plangraph review --repo . --head HEAD`, or the driver's
   REVIEW_CMD). The spawner's native driver does this by default.
3. Repair every HIGH and MED finding, commit, and ask for the reading of the repair. After
   three readings with a HIGH, stop and report: the item is planned anew.
4. Only after a clean reading run the selected tests, then upload.

No test selection, no stamp and no push before the clean reading. The upload and the land queue
refuse a head without a verdict for exactly this head, and a green run that started before it
(`rust/worker-core/src/review_order.rs::tests_follow_review`). A head that differs from the
reviewed one only by a main merge or a small check fix follows the existing delta rules.

Reviewers and researchers work the same way in both modes. A brief that starts with no
skill text names the role in its first lines: follow that role's skill.

## Branches and landing

Follow the batch skills above for branch ownership and the GitHub merge queue.

- `alpha` and `beta` collect nothing. Push nothing new to either branch and cut no train or
  shared integration branch. Land the existing work on `alpha` through the D-7266 tranche
  pull requests, using the ledger of keys and paths per tranche. Keep PR #1449 open as
  the reference until the last tranche lands.
- Start piecewise writers on GPT 6.2 Sol (`gpt-6.2-sol`), at medium effort for clear work and high for hard work.
  Use the batch writer's effort policy for coordinated batches. In both modes, while GPT is rate
  limited, start new writers on Claude Sonnet 5.6 until 45 percent of the Claude week is
  used. After the GPT reset, start new writers on GPT again (D-7786).
- Every model may read every repository for reviews and writing unless the owner excludes one (D-7790).
  Put no secret, credential or real account data in a prompt.
- Use the [review policy](skills/batch-writer/SKILL.md#review-policy) for pull requests, including integration.
  The attended session's landing chain accepts one independent reader (a reader from a different
  model family than every writer of the commits it reads, D-7827) unless more are required.
  The counted split join requires two independent families per scope.
  The attended chain counts GPT and Claude votes on each other's commits on a mixed head,
  while the counted split path excludes every writer family of the range.
- D-7757 extends D-7658. Land a planned addition to a guarded list without asking the owner when its plan item predates
  the work, it serves the intent above, CI is green, and an independent other-family review has no HIGH on the exact head.
  For each guarded path, the review says what is added and confirms that only the planned addition gets through. A check
  that admits anything the item does not name is weaker and stops landing.
  Money, passwords, public access, real personal data and live server changes still go to the owner.
- Keep at most 3 code pull requests in the merge queue at once (D-7449). Never cancel or partly rerun the run of
  a merge group that stands in the queue. A test run whose result is thrown away (a group that left the queue, an
  older head, a closed pull request) may be stopped (D-7745); the land queue tick does it.
- Drop a red pull request from the queue and fix it on its own branch before requeueing. Keep fixes off shared branches.
- A change declares a new capability in its own file `capabilities.d/<ITEM>.toml`
  (`capabilities.d/README.md`). Add nothing to `capabilities.toml`: two pull requests
  that both append to it always conflict.
- When merging `main`, the writer resolves a `.docs-map` conflict by taking the union of
  both sides. Each line is an independent mapping. GitHub's hosted merge ignores the union
  attribute (PR #1456 reported `CONFLICTING` when a local merge was clean). Resolve the
  conflict on the pull request branch until mappings live in per-change fragments.
- Follow "Integration and landing" in `skills/attended-implementer/references/operating-model.md` for landing procedure.

## Every role

- Do your brief and nothing else. If it is unclear, contradicts a rule in this file or
  needs a decision that is not yours, stop and say what is unclear. Do not guess.
- End with the report your role skill names: the files you changed, the verbatim summary
  line of every check you ran, and what you did not finish.
- Start another agent only where your role skill says so; your own review (order above) is always allowed.
- Coding discipline: `skills/coding-principles/SKILL.md`.
- Language: all code is written in Rust with Rust tests. Python is frozen (D-7207): no new
  Python and no changed Python line, tests included. Where Python is wrong or must change,
  build the behaviour in Rust, point the callers at it and delete the Python; the only
  Python edits are deletions and the one line that calls the Rust command. Valve (owner,
  D-7358): up to 10 changed Python lines in one pull request, only to unblock a merge, with
  the Rust port filed as a keeper item the same day and named in the commit. No new shell or
  Node source file and no new line in `tools/new_code_allowlist.txt` without an operator D-id.
- One implementation per capability, reuse before building: first extend our own code, then
  adopt or copy what others have proven, and build new only with the stated reason why neither
  fits. Add no second copy and remove the duplicate you find in your files. Comments state
  behaviour; history goes in commits.
- Never push or merge unless your brief says so. Never change git config. Never bypass
  a hook. Never weaken or delete a test to make it pass.
- Never put a hostname, key, real user path or private project name into this repository.

## Other skills, and when to read them

See [General skills and project fits](docs/general-skills.md) when setting up these skills for a project.

- `skills/parallel-work/SKILL.md`: before assigning concurrent writers or integrating their changes.
- `skills/test-coverage/SKILL.md`: before selecting affected tests, verifying a test
  selector or guard, or investigating coverage, slow tests, or weak assertions.
- `skills/rust-builds/SKILL.md`: before you run cargo build, check, clippy or test, and when a build
  is slow: check first, one package, one build at a time, no target or incremental setting of your own.
- `skills/plangraph-spawn/SKILL.md`: before you dispatch an agent to a host with a card.
- `skills/structured-memory/SKILL.md`: at session start, before a decision and when a durable
  fact appears or changes: recall, remember and supersede in the shared memory graph via `og-memory`.
- `skills/host-setup/SKILL.md`: when a new or reinstalled computer should join the fleet as a placement host, or a host leaves it.
- `skills/mcp-servers-setup/SKILL.md`: when an MCP server is missing or misbehaves.
- `skills/skill-writer/SKILL.md`: before you write a new skill or change an existing one.
- `skills/evidence-acquisition/SKILL.md`: before and after a change that is meant to raise
  throughput, speed, cost efficiency or quality, to measure its effect.
- `skills/profiling/SKILL.md`: before writing or changing heavy computation or I/O.
- `skills/evidence-article/SKILL.md`: when you write up such a change in the evidence folder.
- `skills/scientific-model-building/SKILL.md`: before you build, fit, compare or freeze a model
  (predictive or simulator), and when you review a claim that rests on one.
- `skills/experiment-pages/SKILL.md`: when an experiment or decision test gets its web page, and
  when the overview of all experiments is rebuilt.
- `skills/routing-registry/SKILL.md`: before you change a combo, provider, model or route.
- `skills/router-core/SKILL.md`: at router start and before any router step on more than one item
  (keeper plan batch, GO of a batch PR, grants for several lanes, grouped asks). Apply its
  per-input checklist and hard rules.

Router skills use `router/config` in the router data checkout. It provides
`ROUTER_HOME`, `ROUTING_SRC`, `ROUTER_SESSION_NAME`, `ROUTER_CARD`,
`ROUTER_STATE_DIR` and `COMPAT_LOG`. Read lane handoffs and keeper items
for placement, ownership and other site inputs.

- `skills/router-heartbeat/SKILL.md`: the hourly status digest and read-only verification.
- `skills/router-launch/SKILL.md`: launch, stop and recycle fleet sessions.
- `skills/router-handoff/SKILL.md`: router card, handoff and changelog before a restart.
- `skills/router-accept-record/SKILL.md`: seat record acceptance and the GO-REQ plan block.
- `skills/route-question/SKILL.md`: research, default and operator question routing.
- `skills/fleet-handoff/SKILL.md`: before any long-lived session hands over or stops: the fixed forms
  of the handoff file, the card and the successor's brief.

Instructions for reaching hosts are not a plangraph skill: they live in the repository
that owns those hosts.

## Where the rest is

- `docs/SPAWNER.md`: how the spawner routes, admits and binds verdicts.
- `docs/skills/rule-disposition.md`: every skill rule with the test or card that holds it.
- `changelog.d/`: one fragment per change.
