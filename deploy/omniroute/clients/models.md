# Model routing — OmniRoute first, LiteLLM as fallback

Every agent in this repo (OpenCode CLI/TUI, OpenHands, Claude Code
Desktop, ad-hoc scripts) talks to **OmniRoute on `:<port>`**, which routes
across all connected free tiers with quota-aware auto-fallback. LiteLLM on
`:4000` stays configured as the manual fallback for anyone who prefers it.

## Why OmniRoute over hand-maintained LiteLLM chains

Our LiteLLM config rotted within 3 weeks: Cerebras killed no-card free,
llama-3.3-70b left Groq free, Gemini cut limits 50-80%. OmniRoute's catalog
re-audits this for us, and replaces static lists with live strategies:

| Need | LiteLLM (fallback) | OmniRoute (primary) |
|---|---|---|
| Fallback | Fixed ordered list per tier | 19 strategies: `priority`, `lkgp` (stick to last-good), `headroom`, `auto` (16-factor live scoring) |
| Free tracking | Hand-edited comments | Pool-deduped catalog + `/dashboard/free-tiers` with live used/remaining |
| Multi-key rotation | No | Each connection scored independently |
| Zero-config start | No (needs `.env`) | `auto` answers keyless out of the box |
| Token stretch | No | RTK→Caveman compression 15-95% (content-dependent, don't budget on it) |
| Tool coverage | Manual per-app config | `omniroute setup-opencode` / `run opencode`, 36+ tools, one client key |

Caveats: single-maintainer project shipping very fast (pin your installed
version mentally; dashboard shows it) — which is exactly why LiteLLM stays as
fallback. And OmniRoute recovers from Zen aggregate throttling gracefully; it
does not remove the throttle. ToS: proxying Zen-free carries Anomaly’s
internal-use-only clause — paid/user keys are the clean legs.

## Tier mapping (config lives in `deploy/omniroute/combos.json`)

The generated tier table lists declared legs in fallback order. The gateway
tries eligible legs in order and advances on 429, 5xx, or quota exhaustion.
A route with zero eligible legs is omitted from the apply plan.

<!-- AUTOOS-MANAGED-START models-doc -->
_Generated from `catalog/ai-registry.json` — do not edit by hand. Run `python3 tools/registry.py render models-doc --check` after a registry change; if it fails, run `python3 tools/registry.py render models-doc` and replace the text between the two `AUTOOS-MANAGED-START/END models-doc` markers below with its output._

| Route | Class | Context | Legs |
|---|---|---|---|
| `auto` | mid | 131,072 | (none) |
| `auto/cheap` | cheap | 131,072 | (none) |
| `auto/smart` | mid | 131,072 | (none) |
| `cheaperinference/glm-5.2` | cheap | 128k | ~~cheaperinference `glm-5.2`~~ (unavailable) |
| `cheaperinference/kimi-k3` | cheap | 128k | ~~cheaperinference `kimi-k3`~~ (unavailable) |
| `class-128k` | cheap | 128k | opencode-go `kimi-k3` |
| `class-1m` | cheap | 1M | opencode-go `muse-ember-1.1-free` |
| `class-256k` | cheap | 256k | opencode-go `muse-ember-1.1-free` |
| `deepseek-v4.1-flash` | cheap | 1M | ~~deepseek `deepseek-flash`~~ (unavailable) → ~~opencode-zen `deepseek-v4.1-flash`~~ (unavailable) |
| `groq-qwen3.8-27b` | free | 128k | ~~groq `qwen/qwen3.8-27b`~~ (unavailable) |
| `hf-glm-5.2` | free | 128k | ~~huggingface `zai-org/GLM-5.2`~~ (unavailable) |
| `hf-qwen3.8-27b` | free | 128k | ~~huggingface `Qwen/Qwen3.8-27B`~~ (unavailable) |
| `l1-orchestrator` | cheap | 1M | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` |
| `l1-orchestrator-clean` | cheap | 1M | ~~openrouter `meta/muse-spark-1.3-contributor`~~ (unavailable) |
| `l1-orchestrator-free-only` | free | 1M | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` |
| `l1-orchestrator-paid` | cheap | 1M | (none) |
| `l2-orchestrator` | frontier | 1M | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` |
| `l2-orchestrator-clean` | frontier | 1M | ~~vertex `gemini-3.8-flash`~~ (unavailable) |
| `l2-researcher` | free | 128k | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `nvidia/nemotron-3-super-120b-a12b:free` |
| `l2-worker` | mid | 128k | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `nvidia/nemotron-3-super-120b-a12b:free` |
| `l2-worker-1m` | mid | 1M | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → xiaomi_mimo `mimo-v2.6-flash` |
| `l2-worker-clean` | mid | 128k | ~~vertex `gemini-3.8-flash`~~ (unavailable) |
| `l2-worker-free-only` | free | 128k | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `nvidia/nemotron-3-super-120b-a12b:free` |
| `l2-worker-paid` | mid | 131,072 | (none) |
| `l3-driver` | cheap | 128k | openrouter `nvidia/nemotron-3-super-120b-a12b:free` → cohere `command-a-03-2025` → openrouter `poolside/laguna-s-2.1:free` → cohere `command-a-plus-05-2026` → openrouter `nvidia/nemotron-3-ultra-550b-a55b:free` → bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `cohere/north-mini-code:free` |
| `l3-driver-1m` | cheap | 1M | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `nvidia/nemotron-3-ultra-550b-a55b:free` → xiaomi_mimo `mimo-v2.6-flash` |
| `l3-driver-256k` | cheap | 256k | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `poolside/laguna-s-2.1:free` → xiaomi_mimo `mimo-v2.6-flash` |
| `l3-driver-clean` | cheap | 128k | ~~vertex `gemini-3.8-flash`~~ (unavailable) |
| `l3-driver-free-only` | free | 128k | openrouter `nvidia/nemotron-3-super-120b-a12b:free` → cohere `command-a-03-2025` → openrouter `poolside/laguna-s-2.1:free` → cohere `command-a-plus-05-2026` → openrouter `nvidia/nemotron-3-ultra-550b-a55b:free` → bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `cohere/north-mini-code:free` |
| `l3-driver-paid` | cheap | 131,072 | (none) |
| `l3-implementer` | cheap | 128k | openrouter `nvidia/nemotron-3-super-120b-a12b:free` → cohere `command-a-03-2025` → openrouter `poolside/laguna-s-2.1:free` → cohere `command-a-plus-05-2026` → openrouter `nvidia/nemotron-3-ultra-550b-a55b:free` → bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `cohere/north-mini-code:free` |
| `l3-implementer-clean` | cheap | 128k | ~~vertex `gemini-3.8-flash`~~ (unavailable) |
| `l3-researcher` | cheap | 1M | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `nvidia/nemotron-3-ultra-550b-a55b:free` |
| `l3-researcher-clean` | cheap | 1M | ~~vertex `gemini-3.8-flash`~~ (unavailable) |
| `l3-review-codebase` | cheap | 1M | openrouter `nvidia/nemotron-3-ultra-550b-a55b:free` |
| `l3-review-diff` | cheap | 128k | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` → openrouter `poolside/laguna-s-2.1:free` |
| `l3-review-tests` | cheap | 1M | bazaarlink `deepseek/deepseek-v4-flash-0731free:free` |
| `l3-review-transcript` | cheap | 1M | (none) |
| `local/qwen4-35b-a3b` | cheap | 32k | qwen4-win `qwen4-local` → qwen4-cloud `qwen4-35b-a3b` |
| `mimo-v2.6-flash` | cheap | 1M | xiaomi_mimo `mimo-v2.6-flash` |
| `mimo-v2.6-pro` | mid | 1M | xiaomi_mimo `mimo-v2.6-pro` |
| `opencode-go/glm-5.3-flash` | cheap | 1M | opencode-go `glm-5.3-flash` |
| `opencode-go/kimi-k3` | cheap | 128k | opencode-go `kimi-k3` |
| `opencode-go/minimax-m3` | cheap | 128k | opencode-go `minimax-m3` |
| `opencode-go/qwen3.8-flash` | cheap | 200k | opencode-go `qwen3.8-flash` |
| `opus-5-5` | frontier | 1M | ~~antigravity `claude-opus-5-5-medium`~~ (unavailable) |
| `or-laguna-s-2.1-free` | free | 256k | openrouter `poolside/laguna-s-2.1:free` |
| `or-nemotron-3-super-free` | free | 256k | openrouter `nvidia/nemotron-3-super-120b-a12b:free` |
| `or-north-mini-code-free` | free | 256k | openrouter `cohere/north-mini-code:free` |
| `samba/MiniMax-M3` | cheap | 128k | ~~samba `MiniMax-M3`~~ (unavailable) |
| `samba/gpt-oss-120b` | cheap | 128k | ~~samba `gpt-oss-120b`~~ (unavailable) |
| `spark-1.3-contributor` | cheap | 1M | ~~meta_api `muse-spark-1.3-contributor`~~ (unavailable) → ~~opencode-zen `muse-spark-1.3-contributor-free`~~ (unavailable) |
| `t4-rag` | cheap | 128k | cohere `command-r-plus-08-2024` → openrouter `nvidia/nemotron-3-super-120b-a12b:free` → cohere `command-a-03-2025` |
<!-- AUTOOS-MANAGED-END models-doc -->

The table includes the historical GLM 5.3 Flash declaration. The OmniRoute apply
plan omits its combo under D-7190.

**l2-worker is not context-capped at 128k.** 128k is a display convention inherited
from `opencode.jsonc`, not a curation rule: cost and quality decide what enters
`l2-worker`, so a `gemini-3.8-flash`-class model is welcome whatever its window.
The 1M gate applies to `l1-orchestrator` only, because long-horizon orchestration is the
one role where window size is the requirement. `combos.json` carries
`"context": "128k"` on l2-worker/l3-driver purely to keep the picker's
compaction threshold conservative — do not read it as "models above 128k are excluded".
On `l1-orchestrator` the clamp is honest since TORDER: the route keeps only
≥600k legs (all 1048576, renders 1M).

### Notes per route

The generated table above carries current route declarations, including gated
legs. For runtime availability, use the read-only probes in [Verify it](#verify-it-probe-every-combo).

### Per-model fallback chains (single-model routes, cheapest-first)

A tier combo is a *role*; sometimes a caller pins one model. Each pinned model
degrades along its own chain, cheapest leg first, exactly:

- `spark-1.3-contributor`: **meta_api direct paid → zen (client-bound)**,
  cheapest-first. MUSEAPI 2026-09-27 put the direct Meta
  Model API leg in front: it is the one leg the gateway can address, so the
  combo is back in `combos.json` and the route is servable again. The Zen
  contributor leg still answers only the opencode client (403 for the gateway).
  When it last ran it was ack-proven
  2026-09-22 incl. the `#low` / `#medium` / `#high` effort variants.
- `gemini-3.8-flash`: **gemini free (until throttled) → vertex free → openrouter
  paid twin**. The head rides the Google AI Studio free pool; VTXLEG 2026-09-30
  added `vertex/gemini-3.8-flash` as a second free leg (Vertex AI, separate quota
  pool, 1048576 context); the Google-scoped OpenRouter twin (the bare spelling
  400s — probe-falsified) is now off (DSMAX 2026-09-27). Ack-proven 2026-09-22;
  the vertex leg was already live on the gateway before this combos.json update.
- `deepseek-v4.1-flash`: **back on** — DSBACK 2026-09-28T07:4xZ (operator
  top-up, router balance 19.99 USD measured `is_available=true`). It failed
  closed 2026-09-27T16:4xZ (deepseek 402) and the combo stayed omitted until
  that top-up; the zen 402 and the OpenRouter leg (dropped by DSMAX
  2026-09-27) stay gated.
  Funded it runs **deepseek direct `#low`/`#high`/`#max` → zen paid**,
  cheapest-first (direct head restored L0 2026-09-27T12:55:16Z, measured 200
  through the gateway 2026-09-27T14:5xZ). Exact model only.
- Credit-burn chains (`t2-worker-credit` / `t3-driver-credit`) REMOVED
  2026-09-23 (operator call): breaker fast-skip + cooldowns already demote
  exhausted balances automatically, so deliberate burn chains are redundant.
  Delete the live combos after applying.

**LiteLLM-skip rule:** everything except `l2-worker`/`l3-driver` skips the
`:4000` proxy mirror and the global-litellm tiers entirely — pinned
single-model routes need no static fallback, and the proxy adds nothing for
gemini-free heads, zen-free legs, or the cheaperinference reseller pool.
`tools/sync-router-tiers.py` ignores them by design (it mirrors
`l2-worker`/`l3-driver` only), so `--check` stays green without any
exclusion list.

Every other model in a tier already has its paid twin further down the same
combo (see the mermaid below), so a single-model route for it is the tier
chain truncated at that model — no separate config is required.

### Why l2-worker listed deepseek three times (not three versions of worse)

`l2-worker` carried `cheaperinference/deepseek-v4-flash`, then
`openrouter/deepseek/deepseek-v4.1-flash`, then `deepseek/deepseek-flash` —
same family, **three different doors with three different bills**, ordered
cheapest-first per the sync contract. Two are still gated (the generated table
above shows them struck through): the first two by
`unavailable_legs`/provider-off, and the direct door was gated by the
2026-09-27T16:4xZ 402 until the DSBACK top-up of 2026-09-28T07:4xZ — so the
direct leg answers again and the tier serves gemini → antigravity → **deepseek
direct** → meta_api contributor → free-ai:

| Leg | Door | Billing |
|---|---|---|
| `cheaperinference/deepseek-v4-flash` | partner resale (OpenAI-compatible, own `ci_live_…` key) | your cheap-inference balance; sits between free and paid, never in `*-clean`. Currently gated unavailable. |
| `openrouter/deepseek/deepseek-v4.1-flash` | OpenRouter resale | your OpenRouter credits (last-resort pool). Off entirely — DSMAX 2026-09-27, no credit. |
| `deepseek/deepseek-flash` | DeepSeek API direct | your DeepSeek key (`$13` bulk). 402 since 2026-09-27T16:4xZ, topped up 2026-09-28T07:4xZ (DSBACK, router balance 19.99 USD) — answers again. |

The `v4-flash` vs `flash` ids are the providers' own snapshot names, not a
good-vs-bad ranking — the gateway tries them top-down and hops on
429/5xx/quota, so whichever answers first wins that call. If one door's
key is missing, `apply` skips its legs with a warning and the chain still
resolves through the others.

**The cheaperinference pool is a three-leg allow-list.** `policy.leg_rules`
allows exactly `cheaperinference/kimi-k3`, `cheaperinference/glm-5.2` and
`cheaperinference/minimax-m2.7`, then `deny-cheaperinference` blocks every
other `cheaperinference/*` leg. `deepseek-v4-flash`, `glm-4.5-air` and every
other resold id are denied, so they never serve a `t2`/`t3` leg; the allow
rules are matched against the leg's canonical `omniroute_id` spelling, so a
providers-key spelling such as `cheapinference/glm-4.5-air` cannot slip past
the deny.

### Effort levels (measured 2026-09-27, gateway 3.8.51, opencode v2.0.16)

Effort is a **caller-side suffix** (`omniroute/<route>#<rung>`), not a model id.
opencode v2.0.16 builds a custom provider's variant list from config: a
`variants` **array** of `{id, settings: {reasoningEffort}}`
(`packages/schema/src/config/provider.ts:76-79`); without one it offers only
`low/medium/high` (`packages/core/src/variant.ts:27`), and a declared array
replaces that default, so it lists every rung. The rung is sent as body
`reasoning_effort` (`packages/ai/src/protocols/openai-chat.ts:776-792`). The
2026-09-22 failure (v2.0.12) was the *object* form, which broke the provider.

`tools/sync-ide-models.py` renders the array into the repo `opencode.jsonc`
`providers` blocks from `catalog/ide-models.json`'s `effort_ladder`, which
`tools/registry.py render_ide()` takes from the model of the route's **served
head leg** (the leg that answers, not `legs[0]` — PROVFIX3 finding 8) minus
`none`. Later legs may lack a rung; what a fallback
leg does with it is unmeasured (spec 5.5: clamp to the leg's ladder).

DSBACK 2026-09-28 closed the last gap in that chain: the suffix is no longer
only a *caller-side* choice, the spawner applies it. `apply_effort_rung()`
(`tools/autoos-agent.py`) stamps the rung the resolver scored (`plan["effort"]`,
spec 5.5 — the bucket's, or the card's `override.effort` pinned over it, clamped
to that leg's ladder) onto the **opencode** model id, so a `S3` card routed to
`deepseek-v4.1-flash` reaches the gateway as `#high` instead of the bare combo.
`none` and None emit no suffix — the base model entry carries no reasoning
settings, so the request goes out with no `reasoning_effort` at all — and a rung
the model declares no variant for is dropped rather than invented. A gateway
client (`omniroute run qwen --model <combo>`, `tools/autoos_clients.py`) still
cannot carry it: a combo has no per-effort alias, so there the rung stays
record-only.

**That omission is not "off" on DeepSeek's own API** (DSAMEND, measured
2026-09-28T10:0xZ against `api.deepseek.com` as `deepseek-flash`): a call with
no `reasoning_effort` reasons (20 of 22 completion tokens were
`reasoning_tokens`), because thinking is enabled by default there. The off
switches are the literal `reasoning_effort: "none"` — the vendor's accepted set,
named by its own 422, is `none, minimal, low, medium, high, xhigh, ultra, max`,
so all four rungs of `models.'deepseek-flash'.effort_ladder` are real wire
values — or `thinking: {"type": "disabled"}`; both return no
`completion_tokens_details` and answer immediately. So `#low`/`#high`/`#max` are
faithful for this leg and `none` is the one rung the chain above cannot express:
a resolver that scores `none` for a DeepSeek card still pays for reasoning.
`tests/test_registry.py::DeepSeekNativeEffortLadderTests` pins the rung set
against the measured enum.

Measured 2026-09-27 via `tools/autoos-agent.py run --model
omniroute/l1-orchestrator#xhigh`: before the render `Variant unavailable for
omniroute/l1-orchestrator: xhigh`; after it the call answered, and
`#bogus` is still refused. `#minimal` and `#max` answered too.

**Where the direct surface lives** (full vendor ladder, no gateway):

**Hand entries** (`opencode.jsonc`, outside every `AUTOOS-MANAGED` region, so
`tools/sync-ide-models.py` never rewrites them) are the same passthrough for a
gateway connection that serves provider ids directly: no combo, no fall-through,
one leg — `vertex-3.8-flash` → `vertex/gemini-3.8-flash`, `vertex-3.7-flash` →
`vertex/gemini-3.7-flash` and `vertex-3.6-flash` → `vertex/gemini-3.6-flash`.
(The OVH AI Endpoints trial hand entries `ovh-direct-gpt-oss-120b` /
`ovh-direct-qwen3-coder-30b` / `ovh-direct-qwen3.8-27b` are gone — removed
2026-10-18, D-1816(12): OVH credits ran empty and the `ovhcloud` provider is out
of the registry, so no `ovh/*` hand entry and no `providers.ovhcloud.trains_on_prompts`
note remains here.)
Operator D-255 bounds this whole surface: **no Gemini Pro model, and only Gemini
3.6 / 3.7 / 3.8 Flash**, enforced by `tools/autoos-agent.py`'s
`gemini_model_allowed()` at the spawn door over the model name, the hand entry's
`modelID` and the route's legs — which is why `vertex-pro`, `vertex-flash`,
`vertex-flash-lite` and `gemini-2.5-flash` are gone from this file's hand entries,
and why naming a combo is refused only when EVERY leg of it is off-list:
an off-list leg alongside allowed legs is registry data that stage 2 removes (D-256),
not something the spawn door refuses.
`tests/test_autoos_spawner.py::GeminiAllowListTests` pins the list; the registry and
combos rows on the list's far side are reported for the orchestrator, not edited here.
Under D-284, `gemini-3.8-flash` and `openrouter/google/` spawn pins were held back. Under D-505/D-507, the spawn-pin hold lifts for exactly `omniroute/gemini-3.8-flash` (paid tier, $200 hard stop / $180 warn, private-safe per the cited paid terms); training-leg classification of this pool is F0's business. All other `openrouter/google/*` pins remain refused.

- repo `opencode.jsonc` → `providers.openrouter` with
  `muse-spark-1.3-contributor` (`modelID: meta/muse-spark-1.3-contributor`,
  key via `OPENROUTER_API_KEY`);
- OpenHands → the `openrouter-muse-spark-1.3-contributor` tier profile. It is
  the one profile with `"gateway": "openrouter"`: it names its own endpoint and
  takes the OpenRouter key, not the gateway client key. Both installers and
  `tools/sync-openhands-profiles.py` resolve keys per `gateway`, and the
  suites assert the direct profile gets the right key.

The sync tool uses `pg-spawnd` to publish key-bearing profiles atomically.
On Unix, the profile directory is private and profile files have mode
`0600`, including when a repeat sync repairs an existing file.
For LiteLLM, the sync tool looks for `configuration/litellm/.env` first
and falls back to `deploy/omniroute/clients/litellm/.env`.

## Role labels (display names — the `t*-*` ids are the contract)

The ids are a contract: saved selections, `--only` flags, `opencode.jsonc`
keys and combo names all address tiers by id. They were renamed once
(2026-09-23: `tier1/2/3` → `l1-orchestrator/l2-worker/l3-driver`,
`rag` → `t4-rag`, old ids retired — delete them from the gateway store).
What was missing was a self-explanatory name per tier. The role
label is display only and appears identically in `combos.json` (`$comment`),
`opencode.jsonc` model names, and the web UI router-tiers card:

See the [generated tier mapping](#tier-mapping-config-lives-in-deployomniroutecombosjson)
for the role labels, context declarations, and ordered legs.

## Proven effort ladders & costs (measured 2026-09-23 via provider catalogs)

Gateway combos now carry per-model `variants` blocks derived from the
registry's `effort_ladder` (A6a). Ladders are **non-contiguous** — never assume
`medium` exists. Never forward an unsupported effort (see the clamp rule in
`combos.json`).

| Model | Direct ref | Proven efforts | Marginal cost | Privacy |
|---|---|---|---|---|
| `muse-spark-1.3-contributor` | `openrouter/meta/muse-spark-1.3-contributor` | minimal, low, medium, high, xhigh, max (advertised; `max` = heaviest) | $0.10/$0.20 per 1M | **Trains** (contributor contract) |
| `gemini-3.8-flash` | cheap | 1M | gemini `gemini-3.8-flash` → vertex `gemini-3.8-flash` → ~~deepinfra `google/gemini-3.5-flash`~~ (unavailable) |
| `deepseek-v4.1-flash` | cheap | 1M | deepseek `deepseek-flash` → ~~opencode-zen `deepseek-v4.1-flash`~~ (unavailable) |
| Claude family | CLI subscription only | n/a (no API legs anywhere — audit-enforced) | $0 marginal (seat-metered) | subscription terms, never API-logged |

Claude models deliberately have no direct/API row: the subscription session
must never be exported as an API key, and `audit-router.py` fails any
anthropic/claude model ref in routing surfaces. ChatGPT/Grok legs ship only
where funded — none are funded today, so no rows.

## Client fallback ladder (when the top rung breaks, step down one)

Every client below routes through OmniRoute on `:<port>` with the same
`t*-*` combos, so dropping a rung never changes what answers — only the UI.
No extra binaries: each rung is already in the catalog or ships with the CLI.

| Rung | Client | How it routes | Reach for it when |
|---|---|---|---|
| 1 | OpenHands (Docker app, `:3000`) | `openai/l1-orchestrator` → `:<port>` | Heavy autonomous runs with a sandbox |
| 2 | opencode CLI/TUI (default `omniroute/l1-orchestrator`) | direct → `:<port>` | OpenHands breaks or is overkill — same tiers, no container |
| 3 | `opencode serve --port 4096` | same gateway, browser UI | Headless/remote use: drive opencode from a browser instead of the TUI |
| 5 | Neovim + sidekick (`<leader>aa`) | inherits the repo opencode routing | Terminal editing, lowest resource rung (Pi, SSH) |

OpenCode Desktop, if installed, reads the same `opencode.jsonc` routing and
sits beside rung 2 — it is not in the catalog (downloaded from the vendor,
never vendored here).

**Qoder (`qodercli`, `qoder-desktop`) is in the catalog but is NOT on this
ladder, and cannot be.** Its Custom Models accept a curated provider list only
(Alibaba Cloud Model Studio, DeepSeek, Z.ai, Kimi, MiniMax, Xiaomi MIMO) — there
is no arbitrary OpenAI-compatible base URL, so `:<port>` is not addressable, and
the store it would be written to (`~/.qoder/.models/<uid>/customs`) is encrypted.
Qoder runs on its own subscription auth. AutoOS wires its **MCP servers** (the
four repo-agnostic ones; `omnigraph` stays project-scoped) and stops there. If
you want Qoder's own models available to the *gateway* rather than the other way
round, that is the separate `qoder` oauth provider (`omniroute providers
available --search qoder`: free, alias `if`) — it needs an interactive
`omniroute oauth` login and is not registered by `apply.*`.

**Context limits:** `clamp_route_context()` in `tools/registry.py` bases the
advertised window on the eligible legs. The generated table shows the route
declarations. The client limits in `catalog/ide-models.json` feed OpenCode
and OpenHands context and compaction settings.

**Direct provider models are also the effort-control surface** (see the
effort table below): `openrouter/meta/muse-spark-1.3-contributor#minimal`
through `#xhigh` are ack-proven, while the gateway combos resolve only
`low/medium/high`. Reach for a direct model when you need the ladder; reach
for a combo when you need fallback routing.

**Sensitive data work:** Verify the prompt-training policy of every eligible
leg before choosing a route. The declared OpenRouter Muse Spark contributor
leg of `l1-orchestrator-clean` trains by contract and is currently unavailable
in the generated table. Keep sensitive prompts off that route even if a
future configuration makes the contributor leg available.

**Meta direct:** unregistered since 2026-09-23 (openrouter-first decision):
`apply.*` no longer maps the Meta key to `muse-code` — the installed
OmniRoute's `muse-code` catalog ships Llama models only with an empty outbound
URL (`providers test-all`: `muse-code: Invalid outbound URL`, OmniRoute 3.8.50
defect open upstream), and no combo leg references it. Spark routes via
OpenRouter/Zen contributor legs only; the direct Meta API stays available via
the opencode `meta` provider (own key, own billing). Re-check after an
OmniRoute upgrade: if `providers test muse-code` passes, a `meta-direct` paid
leg may rejoin (re-add the mapping + legs + tests together).
Cloudflare Workers AI needs its Account ID in the dashboard before it can
serve, so it is registered but unused.

Guardrails for weak autonomy: slice tasks small, verify after each loop, keep
a human checkpoint on unattended l1-orchestrator runs. Respect quota shapes: GPT-OSS legs
want short prompts (TPM caps), sambanova legs are $5-credit overflow.

## Apply the config (first run and after edits)

```bash
./deploy/omniroute/apply.sh --dry-run   # preview what it would change (no GO needed)
# A live apply mutates the gateway, so fleet rule D-825 requires an explicit judge GO
# naming this checkout's sha (a judge run id, D-<n> or OS-<n>):
./deploy/omniroute/apply.sh --go <ref> --go-sha "$(git rev-parse HEAD)"   # registers keys, builds combos
omniroute simulate --combo l1-orchestrator            # shows the resolved fallback tree
```

The ref must name an artefact that EXISTS — a decisions-log line, a QUESTIONS/ANSWERS
item, a worker record — not merely look like one; `--go-offline` waives the lookup and
logs it. What each shape is checked against is in
[the GO reference](../configuration/README.md#the-go-reference).

```powershell
.\deploy\omniroute\apply.ps1
.\deploy\omniroute\apply.ps1 -DryRun
omniroute simulate --combo l1-orchestrator
```

Apply reads `configuration/api-keys.yml` ([guide](api-keys.md)); providers
without a key are skipped, combos are replaced in place, unknown model refs
are dropped with a warning. If it says it could not read `/v1/models`, the
`omniroute:` client key in that file is not accepted for catalog reads —
routing still works, but re-run after fixing the key to get validation.

The browser UI shows the same state without ever showing a key value:

![AI providers card: 13 of 13 configured, from configuration/api-keys.yml](assets/webui-providers.png)

## Known quirks on this machine (verified 2026-09-20)

- **Groq and Cerebras sit behind Cloudflare** and answer `error 1010` to
  Node's default User-Agent. The fix is a per-connection
  `providerSpecificData.customUserAgent` (`curl/8.7.1`); `apply` sets it.
  Without it, both providers fail with a 403 that looks like a network block.
- **Muse Spark needs a real output budget.** It spends tokens on hidden
  reasoning first; `max_tokens` under ~100 produces an empty response
  (`upstream_empty_response`). OpenCode always sends a real budget, so this
  only bites hand-rolled curl probes.
- **Zen paid legs can return 402** ("requires an opencode API key"): check
  the balance and key setup in the Zen console.
- **"All credentials for model gemini-3.7-flash are cooling down" inside
  opencode is a HAND-PICKED model, not a combo.** Corrected diagnosis
  2026-09-22 (the first pass wrongly called these synthetic self-tests — the
  request body is a real opencode call): the call-log entry has
  `comboName: None`, `requestedModel: gemini/gemini-3.7-flash`, `model:
  gemini/gemini-3.7-flash`, **1.2 MB body / 1935 messages**, and the upstream
  answer is the gemini free-tier 429 (`Quota exceeded for metric
  generate_content_free_tier_input_token_count, limit: 250000`). So an
  opencode session had `gemini-3.7-flash` selected directly, bypassed every
  combo, and blew the per-minute free input quota in one huge turn.
  Nothing in this repo references `gemini-3.7-flash`: the combos pin
  `gemini-3.8-flash`, the writers emit only combos, and the gateway keeps a
  bare `gemini-3.7-flash → openrouter/google/gemini-3.7-flash` alias in its
  own `modelAliases` table. If opencode's picker offers it, it is a legacy
  direct entry, not a routing failure. **Fix the session, not the config:**
  re-select `omniroute/l2-worker` (its zero-quota gemini leg plus six overflow
  legs) or any other combo, and remember a direct non-combo model gets no
  fallback chain and no quota protection. Triage rule stays: read
  `comboName` first — `None` means a direct model, whatever the surface.
- **Meta direct (`muse-code`) is unregistered** since 2026-09-23
  (openrouter-first): it shipped an empty outbound URL in OmniRoute 3.8.50
  (`Invalid outbound URL`, red on the dashboard topology), even for its own
  Llama models, and no combo leg referenced it. Spark routes via
  OpenRouter/Zen contributor legs. Re-check after an OmniRoute upgrade.
  Use OpenRouter's contributor legs meanwhile.
- **Cloudflare Workers AI needs the Account ID** in the dashboard before it
  can serve, so it is registered but not routed.
- `/v1/models` returns 401 for a normal client key in this build; `apply`
  warns instead of silently skipping validation, and `omniroute simulate
  --combo <name>` shows the resolved chain without spending tokens.

## Run it

```bash
npm install -g omniroute
omniroute                       # dashboard http://localhost:<port>
omniroute doctor                # config, ports, runtime, liveness
omniroute providers test-all    # every connection, at once
omniroute setup-opencode        # writes opencode's own config (global;
                                # repo opencode.jsonc still wins by precedence)
omniroute run opencode --model auto/smart   # zero-config launch, nothing written
```

Keys: dashboard → Providers → + Add Provider ([guide](api-keys.md)).
Client key: dashboard → api-manager → Create API Key → env
`AUTOOS_OMNIROUTE_KEY`. Fallback router: `configuration/litellm/` +
`LITELLM_MASTER_KEY` (`litellm --test` after first start).

### From a fresh OS to a working agent stack

```powershell
.\setup.ps1 -Profile ai-coding -Yes                  # install the stack
Copy-Item configuration\api-keys.example.yml configuration\api-keys.yml   # fill in
.\deploy\omniroute\apply.ps1                  # register keys, build combos
.\configuration\start-stack.ps1 -App opencode        # gateway + app, wired
```

Bash equivalents use `./deploy/omniroute/apply.sh` and
`./configuration/start-stack.sh opencode`.

| App | Start (after keys are in) |
|---|---|
| OpenCode CLI / TUI | `.\configuration\start-stack.ps1 -App opencode` (or `opencode`) |
| Neovim + sidekick | `.\configuration\start-stack.ps1 -App nvim`, then `<leader>aa` |
| OpenHands | `.\configuration\start-stack.ps1 -App openhands` (needs Docker Desktop running) |
| Any CLI, zero config | `omniroute run <tool> --model l2-worker` (injects env, writes nothing) |

`omniroute run opencode --model l3-driver` launches opencode with the gateway env
injected and the model preset — no config file is written, so it is the fastest
way to test routing. The repo's `opencode.jsonc` does the same thing
persistently. What lives where: [configuration/](../configuration/README.md).

## Verify it (probe every combo)

`apply` can prove the result end to end: it sends one tiny request to every
combo and reports what answered. Cheap (a few hundred tokens per combo),
idempotent, and the right way to check after provider or key changes:

```bash
./deploy/omniroute/apply.sh --probe --go <ref> --go-sha "$(git rev-parse HEAD)"
```

```powershell
.\deploy\omniroute\apply.ps1 -Probe
```

A failing combo prints the full upstream error. The dated results of the last
run are in [verification](verification.md).

## Verified provider IDs (live `omniroute providers available`, v3.8.50)

Use these IDs when registering keys or building priority combos. `free`
flag = free tier tracked in-catalog (verify current terms in-dashboard):

| ID | Alias | Free | Notes for our tiers |
|---|---|---|---|
| `gemini` | `gemini` | yes | Explorer: Flash pooled |
| `groq` | `groq` | yes | Looper: per-model 200K TPD caps |
| `mistral` | `mistral` | yes | Keyed account — the **plan**, not the vendor page, sets the caps; see the measured row below |
| `deepseek` | `ds` | yes | Planner: 5M signup, 30-day expiry |
| `moonshot` / `kimi` | `moonshot` | — | Kimi direct; coding keys via `kimi-coding-apikey` |
| `openrouter` | `openrouter` | yes | Contributor $0.10 + `:free` pool ($10 → 1000 RPD) |
| `meta-llama` | `meta` | — | Meta-direct contributor on own credits |
| `opencode-zen` | `opencode-zen` | — | Zen paid + rotating free (`oc/…`) |
| `zenmux` | `zm` | yes | Free Zen multiplexer |
| `cohere` | `cohere` | yes | RAG/rerank, 1k calls/mo eval terms |
| `cloudflare-ai` | `cf` | yes | 10k Neurons/day shared |
| `llm7` / `nara` / `siliconflow` / `sambanova` | same | yes | 150M / 210M / uncapped / 20 RPD overflow legs |
| `kilo-gateway` | `kg` | — | Rotating Auto-Free set |
| `pollinations` / `huggingface` / `stepfun` | `pol` / `hf` | yes | Keyless/uncapped opportunistic legs |
| `cerebras` | `cerebras` | trial | $5 credit + card only — not a free leg |

Check more any time: `omniroute providers available --search <text>`.

**Mistral plan limits, measured 2026-09-28 (MISTRALFIX).** A direct request to
`api.mistral.ai` with our own key, reading the `x-ratelimit-*` headers per model,
shows what *this plan* answers — the vendor's published ladder does not:

| model | status | req/min | tokens/min |
|---|---|---|---|
| `mistral-small-latest` | 429 | 0 | — |
| `devstral-latest` | 429 | 0 | — |
| `mistral-medium-latest` | 429 | 0 | — |
| `magistral-medium-latest` | 429 | 0 | — |
| `mistral-large-latest` | 403 | — | — |
| `codestral-latest` / `mistral-code-latest` | 200 | 125 | 625000 |
| `open-mistral-nemo` / `ministral-8b-latest` | 200 | 188 | 625000 |

The gateway's own 7-day log agrees on the first row: `mistral/mistral-small-latest`
failed 51 of 51 calls. The two models this registry carries a record for are
recorded on `providers.mistral.limits` (that table is the one home for the
numbers); a leg at `rpm: 0` — or flagged `plan_available: false`, the 403 shape —
is skipped by `tools/registry.py plan_dead_reasons()` with the reason
`plan: 0 rpm`, so a fallback chain can no longer end on a model that cannot
answer. `mistral-small-latest` was consequently removed from every route that
listed it.

**The replacement, measured through the gateway 2026-09-28 (MISTRALFIX2).** The
operator's rule was: replace `mistral-small` with Mistral Codestral wherever it
was a leg, and where both codestral siblings answer, take `mistral-code-latest`.
Three calls each through the gateway (`max_tokens 4096`,
`work/L1-routing/MISTRALREPL.probe.jsonl`): `mistral/mistral-code-latest` 3/3
200 (p50 0.3 s), `mistral/codestral-latest` 3/3 200 (p50 0.3 s),
`mistral/mistral-small-latest` 0/3 (429) — the gateway agrees with the table
above. So `l3-driver` keeps `mistral/mistral-code-latest` as its head (it was
already L1, so nothing was added), `codestral-latest` is registered as the
tested alternative (`models.codestral-latest`, with its measured limits row) and
is deliberately **not** a leg of any route, and the freed slots in
`l2-worker-clean` / `l3-driver-clean` stayed empty: `mistral-code-latest`
trains on prompts (`models.mistral-code-latest.trains_on_prompts`), so spec 3.1
rule 3 rejects it in a `-clean` route and `registry.py validate` exits 1 if it is
listed there. Those twins are where a `privacy=sensitive` card lands, so one
live leg (`deepseek/deepseek-flash`, their head) beats a second leg that would
bill private prompts to a training pool.

## Connect each app (key = `AUTOOS_OMNIROUTE_KEY`)

- **OpenCode** — repo default already points at `:<port>`
  (`omniroute/tierN`, `litellm/tierN` kept as fallback). Per session:
  `/models`. Unattended: V2 allow-permissions in global config (see below).
- **Neovim + sidekick** — `install_lazyvim` enables the `ai.sidekick` extra;
  `<leader>aa` runs opencode, which inherits the repo routing.
- **Claude Code / Codex / others** — `omniroute run <tool>` injects env per
  process, or `setup-*` writes the tool config. Base URL `…:<port>/v1`.
- **Headless boxes** — `server` profile ticks `opencode-cli` + `neovim`.
- **Unattended permissions** (OpenCode V2 — `providers`/`permissions`, not
  the V1 `provider`/`permission` shape in old blog posts):
  ```jsonc
  { "permissions": [
    { "action": "edit", "resource": "*", "effect": "allow" },
    { "action": "shell", "resource": "*", "effect": "allow" },
    { "action": "shell", "resource": "rm -rf *", "effect": "ask" },
    { "action": "shell", "resource": "sudo *", "effect": "ask" } ] }
  ```

## Routing map

Use the generated tier table above for provider order and gating. A struck-through
leg or an empty chain can appear in the registry while the gateway omits it.
Billing and prompt-training policy follow the eligible provider and plan for
each leg. Check current terms before sending sensitive prompts or starting a
metered run.

## OmniRoute ↔ LiteLLM sync contract

Two files can describe the same tiers, so each has exactly one owner and one
job. **Where they disagree, `combos.json` is right.**

| Surface | Owns | Must not do |
|---|---|---|
| `deploy/omniroute/combos.json` | **The truth for tier leg order.** Every `tierN` / `tierN-clean` combo, in `priority` order, free legs before the paid overflow order. This is what `apply.*` pushes to `:<port>` and what the agents actually call. | List providers without keys (apply skips them with a warning) or a model ID the live catalog does not know. |
| `configuration/litellm/config.yaml` | **A static mirror of `l2-worker` and `l3-driver`** (plus `l1-orchestrator` spark), used only when the user deliberately types `litellm/tierN`. LiteLLM resolves its own `model_list` order, so the mirror is a fallback, never a second source of truth. | Introduce a leg that is not in `combos.json` for the same tier, or promise a window/limit `opencode.jsonc` does not declare. |
| `catalog/ide-models.json` | **The client-facing model list**: which gateway model ids every surface offers (opencode, OpenHands), their display names and token windows. The 1M tier is `1000000` everywhere. | Decide which model answers, or carry leg order. |
| `opencode.jsonc` | The agent→tier pinning with spawn fences. Its `providers.omniroute/litellm.models` are a **generated copy** of the catalog between `// AUTOOS-MANAGED` markers. | Hand-edit inside the markers, or decide which model answers. |

**The rule a sync script enforces** (the script itself is L2-B's; this is the
contract it must satisfy):

1. **Order is derived, never authored twice.** Read `combos.json`; for each tier
   take the ordered model list. The LiteLLM mirror for that tier must be the
   same models in the same relative order, **minus** the legs LiteLLM cannot
   address and **plus** nothing. A model present in the LiteLLM mirror but
   absent from `combos.json` is a hard failure.
2. **Subset, in order.** LiteLLM may mirror *fewer* legs (e.g. it drops the
   `cheaperinference/*` reseller pool and the Zen free promo), but the legs it
   keeps must keep their relative order. Reordering is a failure even when the
   set matches.
3. **Cheapest-first across the whole tier (curatorial, review-enforced).**
   Walk the merged order against the paid-overflow ranking (free pools →
   cerebras → sambanova → cheapinference → deepseek → openrouter, zen tail)
   and fail on any leg that bills more than a later leg in the same tier.
   Cheap-inference sits *before* deepseek-direct: resale is ~30% under list.
   `meta` is out (unregistered 2026-09-23). The script checks rules 1–2;
   this ranking is checked by review until a price feed exists.
4. **Preserve route gating.** A mirror must exclude unavailable legs. Confirm
   the training terms of every mirrored leg before routing sensitive data.
5. **`context` is not cross-checked.** `combos.json`'s `"context"` keys and
   LiteLLM's `rpm` hints are conservative display values; the script must not
   fail a tier whose models exceed them (l2-worker is deliberately ungated — see
   above).
6. **Idempotent and dry-runnable.** Two runs in a row must produce byte-identical
   output; the script reports the diff it would make and exits non-zero on a
   violation rather than rewriting silently.

## Change the defaults

Tier ids, display names and windows in `catalog/ide-models.json`, combos in
the OmniRoute dashboard, static chains in `configuration/litellm/config.yaml`.
Per-user overrides go in `~/.config/opencode/opencode.jsonc` (global merges
under project).

Add, rename or resize a client-facing model by editing the hand-curated
source `catalog/ai-registry.json`, then regenerate the generated catalog
with `python3 tools/registry.py render ide --out catalog/ide-models.json`,
then run `python3 tools/sync-ide-models.py`: it regenerates the
`opencode.jsonc` model blocks and the token windows in
`configuration/openhands/tier-profiles.json` and `config.toml`
(`--check` shows drift, exit 1). The OpenCode user-config
writers read the catalog at install time. The OpenHands spec keeps its own
profile **order** — the app holds at most 10 profiles, pushed in that order.

Edit tier order in `deploy/omniroute/combos.json` — that file is the
single source of truth. `configuration/litellm/config.yaml` mirrors it inside
its `# AUTOOS-MANAGED-START/END` blocks; run
`python3 tools/sync-router-tiers.py` to re-mirror, or `--check` to see drift
(exit 1). Hand-editing inside those markers is overwritten. Never hand-order
a LiteLLM chain (see the sync contract above).
