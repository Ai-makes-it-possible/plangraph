# plangraph: instructions for every agent

The intent is to have a full self-orchestrating system that is fast and efficient and can run on multiple hosts at the same time, doing automated load balancing, spawning, feeding, with an oversight agent and a web page that is the single point of contact with the full system. The main goal is to have one single intense planning session, which then is converted into a plan graph, and the agents then follow this graph, fix issues themselves, and continue until all items are done.

Every agent that works in this repository follows this file (CLAUDE.md imports it).
Skills live only in this repository, under `skills/`; the AutoOS repository holds none.
This file is the index of the skills: every skill directory is named here with the moment
to read it, and there is no separate index skill.

## Your role

Your brief or prompt names your role. Read the skill of that role before you act. When a
brief starts with a skill's text, that text is the skill: do not look for another copy.

- Batch writer (one or more items in one session, own review and fix loop):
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

- Batch mode (the default): the brief starts with the batch-writer skill and lists one or
  more items. The writer implements them, has its head reviewed by another model family
  and fixes the findings, all in one session.
- Single-task mode (work mode `piecewise`): the brief starts with the implement skill and
  holds one closed task. The writer implements it and reports; its orchestrator starts
  the review and sends findings back as a new brief.

Reviewers and researchers work the same way in both modes. A brief that starts with no
skill text names the role in its first lines: follow that role's skill.

## Branches and landing

Work moves from a `codex/batch-<topic>` branch based on green `main` to a pull request
against `main`, through review and the GitHub merge queue, then to `main`. Pull requests
run in parallel and merge automatically when the queue's required checks are green.

- `alpha` and `beta` collect nothing. Push nothing new to either branch and cut no train or
  shared integration branch. Land the existing work on `alpha` through the D-7266 tranche
  pull requests, using the ledger of keys and paths per tranche. Keep PR #1449 open as
  the reference until the last tranche lands.
- Start new writers on GPT 6.2 Sol (`gpt-6.2-sol`), at medium effort for clear work and high for hard work.
  While GPT is rate limited, start new writers on Claude Sonnet 5.6 until 45 percent of the Claude week is
  used. After the GPT reset, start new writers on GPT again (D-7786).
- Every model may read every repository for reviews and writing unless the owner excludes one (D-7790).
  Put no secret, credential or real account data in a prompt.
- Review each pull request, including integration, with a family outside every writer family.
  One reader is enough; a second family reads only where the item's card asks for it.
  Muse Ember reviews first, then Gemini when it has quota. When both are unavailable, Claude Sonnet 5.6
  at high effort reviews what GPT wrote and GPT 6.2 Sol what Claude wrote. Never wait for a model without quota.
  Nobody reads a commit of the own family. Where GPT and Claude both wrote, each reads the commits of the
  other. A merge resolved by hand counts as a commit of the one who resolved it. The votes of a mixed head
  together cover the whole diff and every guarded path (D-7827, D-7828).
  Require a delta vote for a strict fix tail.
- D-7757 extends D-7658. Land a planned addition to a guarded list without asking the owner when its plan item predates
  the work, it serves the intent above, CI is green, and an independent other-family review has no HIGH on the exact head.
  For each guarded path, the review says what is added and confirms that only the planned addition gets through. A check
  that admits anything the item does not name is weaker and stops landing.
  Money, passwords, public access, real personal data and live server changes still go to the owner.
- Keep at most 3 code pull requests in the merge queue at once (D-7449). Never cancel or partly rerun the run of
  a merge group that stands in the queue. A test run whose result is thrown away (a group that left the queue, an
  older head, a closed pull request) may be stopped (D-7745); the land queue tick does it.
- Re-review only the diff from the last reviewed head to the new head. A stored pass still
  counts for unchanged reviewed blobs. A merge of `main` alone or a `.docs-map` union
  requires no re-review of unchanged code.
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
- Start another agent only where your role skill says so.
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
