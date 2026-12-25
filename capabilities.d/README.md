# Capability declarations of one change

A change that adds a command, a subcommand, a named check or another entry point declares it in its
own file here: `capabilities.d/<ITEM>.toml`, named by its keeper item (several parts of one item:
`<ITEM>-<n>.toml`). The form is the one of `capabilities.toml`:

```toml
["plangraph example command"]
documentation = "docs/example.md#section"
```

- `pg-policy --check-changelog-docs` reads `capabilities.toml` and these files as one set
  ([checks](../docs/ci-gate.md#capability-declarations)).
- `capabilities.toml` keeps the declarations it has. Correct or remove a row there, add none.
- Declare a command once. Search first: `git grep -F '["<command>"]' -- capabilities.toml capabilities.d`.
- When you merge `main` into a branch that appended to `capabilities.toml`, take the file of `main` and move
  the added rows into the fragment of the branch.
