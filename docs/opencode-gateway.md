# OpenCode gateway provider URLs

The spawner reads its provider block from plangraph's shipped
`configuration/opencode/providers.json`, not an external checkout. A non-empty
`PLANGRAPH_PROVIDERS_FILE` overrides that file with an operator-selected file
(JSON or JSONC). To refresh it, copy the `providers` block of the operator's
gateway config into a `{"providers": {...}}` file, omitting unrelated providers;
credentials must remain environment-variable references, never secret values.

A model's key is the id a route leg asks for; its `modelID` is the id the
provider serves. When a provider retires an id, change only `modelID`: the keys
`muse-ember-1.1-free` and `subq-savant-1.4-free` of `opencode-go` reach
`muse-ember-1.1` and `subq-savant-1.5`.

Routing and launch preparation use the resulting overlay to read the requested
provider and model's context limit and effective output reserve. Effort variants
inherit the base model's limits when the renderer supplies the variant. The
request bound is the context limit minus the effective output reserve, subject
to the route's ceiling. A missing limit uses the leg's compatibility bound. A
malformed model limit refuses the leg. Launch preparation reads the current
overlay again and passes the bound to the daemon for final prompt admission,
including any diff the daemon adds.

The per-run overlay and renderer route both `mimo` and `omniroute` through
the configured gateway. Witness-required review routing applies the same
overlay and renderer to each gateway candidate before checking eligibility.
The overlay's `review_child_env` builds the review environment with the spawner's
default review routing headers. Listener discovery and witness
eligibility use this shared environment, so both evaluate the gateway URL
rendered for the review. If MiMo or OmniRoute rendering refuses a configuration,
listener discovery reports no address and witness admission reports the refusal.

The renderer first honours a valid child OmniRoute
provider URL already present in `OPENCODE_CONFIG_CONTENT`, including a
`gateway_url` supplied to `build_child_env` in the spawner/keeper config.
Only when no valid child URL is present does it consider `OMNIROUTE_BASE_URL`,
`PLANGRAPH_GATEWAY_URL`, then the transitional `AUTOOS_OMNIROUTE_URL`.
When building a new child config, `OMNIROUTE_BASE_URL` takes precedence over
`PLANGRAPH_GATEWAY_URL`, then the config's `gateway_url`.
The overlay preserves that resolved child URL instead of replacing it with the
root config's exact `{env:PLANGRAPH_REVIEW_URL}` placeholder. Other environment
placeholders retain their root precedence. Concrete root URLs still take precedence
over generic generated values; only an explicit per-run gateway override
displaces them. A generated URL alone is not evidence of such an override.

Both gateway providers receive the same validated URL through the renderer's
shared provider loop, including both `settings.baseURL` and any existing
`options.baseURL` (and under a singular `provider` block if present), and
receive `AUTOOS_OMNIROUTE_KEY` in `env` when routed through the configured
gateway so a root config's direct MiMo endpoint or direct key never bypasses
gateway call-log witnessing. A path-less origin gains `/v1`; a configured path is
preserved, including a gateway's MiMo path. This does not require
`PLANGRAPH_REVIEW_URL`, and setting that review-only variable does not override
the configured per-run gateway. The tool-less review API still requires its
own explicit URL or review URL variable.

If neither deployment config nor a concrete provider URL resolves the active
gateway provider, rendering returns the same named refusal for MiMo and
OmniRoute: `not_served_on_host: gateway_base_url_unresolved`. Unresolved
environment placeholders do not count as URLs; there is no localhost default.
Credential handling is unchanged: config contains environment references, not
credential values, and rendering does not read or log keys. The shared validator
refuses URL userinfo, queries, fragments (including bare delimiters), and
non-HTTP(S) schemes; a refusal leaves the caller's config unchanged.

Plain-shell CLI runs resolve a missing deployment endpoint from
`plangraph/omniroute-base-url` under XDG_CONFIG_HOME (otherwise HOME/.config).
The witness and child configuration share the same resolver; private call-log
credentials stay in the parent. Existing explicit child URLs and config-only
root-placeholder precedence remain unchanged.

## Fleet endpoint read-back

On each configured host, set the central HTTPS endpoint from site config for
the service and CLI parent. The route reader uses the first configured value
from `OMNIROUTE_BASE_URL`, `PLANGRAPH_GATEWAY_URL` and the host endpoint file.
It reads `GET /api/providers` at the management base, with a trailing `/v1`
removed. A child-only setting leaves that parent lookup independent.

Check the final child API path from dry-run launch preparation. Inspect
`OPENCODE_CONFIG_CONTENT`, the winning root provider overlay and the renderer's
transitional override. A caller with a `gateway_url` mapping can pass it to
`build_child_env`. The ordinary runner uses the process and host settings.
Record the matching parent and child revisions in the attended receipt.

## Client and management credentials

The host key reader uses `AUTOOS_OMNIROUTE_KEY` first, then
`~/.config/plangraph/omniroute-client.key` for gateway legs. On POSIX the
current user must own the regular file and its containing directory, with
modes `0600` and `0700` or stricter. An absent file allows the legacy key
source. An invalid file leaves the key unresolved. The renderer keeps an
environment reference in the child configuration. This guidance carries
forward attended commit `6376eec1a`.

The Rust call-log reader prefers a nonblank `PLANGRAPH_GATEWAY_LOG_TOKEN`.
It then uses the file named by `PLANGRAPH_GATEWAY_LOG_TOKEN_FILE`, which
accepts `~/` paths. The default is `plangraph/omniroute-mgmt.key` under
`XDG_CONFIG_HOME` or `$HOME/.config`, alongside the configured endpoint file.
The credential must be a regular owner-only (0600) file. The Python
provider-state and quota-utilization readers in `quota_snapshots` use
`opencode_render.load_token` with the same precedence and a `$HOME/.config`
default. The gateway client key is never sent to a management endpoint.
Harness children and model discovery receive neither the management token
nor its file path.

Shipped MiMo model cards in `configuration/opencode/providers.json` and the
fallback `_mimo_template()` in `opencode_render` carry a `body.reasoning.max_tokens`
cap strictly below their output limit (`32768` on the 65536 template, `65536`
on the 131072 shipped/runtime cards). The OmniRoute provider declares `cx-gpt-6.2-sol`
and `cx-gpt-6.2-astra` in place of retired `cx-gpt-6.1-sol`.
