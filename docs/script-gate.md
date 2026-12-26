# Script gate

`pg-hook script-gate` reads one PreToolUse JSON object. Its first part records script writes and execution as G1 and G2. It keeps a private JSONL event log under the Plangraph state directory. Events carry the host, time, rule and register decision. The gate keeps tool arguments and script content out of that log. An unavailable gate raises `SCRIPT-GATE-ALARM` and the tool call continues.

The host configuration is `plangraph/script-gate.json` in the user configuration directory. Set `host`, `clones`, `watch_roots`, and `main_checkout` to that computer's configured identity and absolute paths. Known clones have a Git directory or worktree pointer. G1 and G2 resolve operands outside those checkouts, including symlinks. The hourly inventory traverses `watch_roots`. Set `unit_directory` and `manifest_units` for its unit count. The optional `launch_state` points to the fleet's existing launch register.

## Register

`plangraph script-gate register FILE ITEM FUNCTION PURPOSE` registers a repair with its digest and the observed main commit. `freeze` uses the same arguments for an existing replacement candidate. The CLI resolves mutation privileges against the live Claude process and the fleet session register. Keeper accepts mutations through the router principal and requires an existing item. `sync` refreshes the per-host local copy of the committed Keeper register. The hook uses that copy, so a check does not wait for a network request.

A repair reaches its limit at five main merge commits. `extend HASH` gives one extension to ten commits while the item is claimed or in review. A replacement hash keeps the original count and clocks. If the local history cannot establish the count, the register uses the original timestamp and expires after five hours. `retire HASH` ends a registration. `gap` lists repair items with expired registrations.

## Hourly count

`plangraph script-gate count` reports the local hour and inventory. `count --publish` refreshes the register and publishes a per-host count to Keeper. An incomplete scan reports its unreadable inputs. A missing observation cannot establish that the gate is alive.

`plangraph setup apply --component script-gate-hooks` adds the Codex registration and writes the hourly systemd user units. It preserves other entries and leaves activation to deployment. Claude's repository settings send the corresponding tool calls to the same Rust gate.

The OpenCode leg is still open and will ship with its Rust launcher.

The plan Telemetry page reads seven days of hourly counts from Keeper using its existing plan-reader credential. It only labels hosts already present in the plan inventory.

## Keeper route

`POST /v1/script_gate` accepts the router principal. The payload names one host and one operation, `sync`, `mutate` or `count`. A mutation names the registered session and carries a typed register operation. Keeper journals the change and returns its committed sequence and register rows for that host. Counts are separate tagged observations in the Keeper journal.
