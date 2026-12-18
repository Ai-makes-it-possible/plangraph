# Installed B16 replay

The installed CLI and MCP replay test verifies the release receipt and checks
wait, status, and active PS using 12 synthetic pairs from
`rust/pg-spawnd/tests/fixtures/runstate/b16.tsv`. With `PLANGRAPH_B16_BUNDLE` set,
the test publishes the supplied records with their original IDs, timestamps,
routing fields, and exit facts. [B16 bundle layout](../spawner-ps.md#b16-bundle-replay).

```sh
cd rust
PLANGRAPH_B16_BUNDLE=/path/to/bundle cargo test -p pg-spawnd --test runstate_generation -- --exact replay::owner_state_replay
```
