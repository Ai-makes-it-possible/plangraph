# Installed B16 replay

The routine installed CLI and MCP test verifies the release receipt and checks
wait, status, and active PS using 12 synthetic pairs from
`rust/pg-spawnd/tests/fixtures/runstate/b16.tsv`.

The opt-in B16 replay requires `PLANGRAPH_B16_BUNDLE` to point to an extracted
bundle. It publishes those pairs with their original IDs, timestamps, routing
fields, and exit facts. [B16 bundle layout](../spawner-ps.md#b16-bundle-replay).

```sh
cd rust
PLANGRAPH_B16_BUNDLE=/path/to/bundle cargo test -p pg-spawnd \
  --test runstate_generation -- --ignored --exact replay::owner_state_replay
```
