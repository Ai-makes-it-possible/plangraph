# Full CI on GitHub merge groups

The merge queue checks the combined candidate before it lands on `main`.
An affected selection can omit suites that the combined candidate needs.

On `merge_group` events, `tests.yml` compares the queue head with its event
base. A nonempty diff confined to Markdown, TSV and `.card.yaml` files under
`docs/specs/` and changelog fragments runs `scrub`, `file-size`, `new-code-lang`,
`changelog-docs` and `ci-gate` when the base supports that class. A registered Rust input,
including any docs-map policy file, requires full CI.

For every other merge group, `tests.yml` runs `plangraph ci select --full` on the
queue checkout. The selector enables every suite and leaves the Rust package
list empty so the Rust jobs cover the workspace. Both selections publish the
merge group's comparison base.

The required `ci-gate` evaluates the job results with the comparison-base
policy. For a docs-only claim, it independently classifies the exact event
base and head and requires successful selection and always-on policy checks.
A full merge-group run requires `full=true` and empty affected, reuse,
duplicate and Rust package outputs. The supplementary job checks validate
the additional jobs selected for the full candidate.

## Acceptance

- The workflow selector test exercises the queue, PR, push and dispatch paths.
  It checks that docs-only queue diffs select the always-on policy checks and the
  required gate, and that other queue diffs select every suite.
- A registered Rust input, a disallowed file kind or a rename between code and
  documentation cannot supply a docs-only gate result.
- The required gate rejects a successful affected rollup on a merge group,
  rejects missing or conflicting tier outputs, and requires the Rust archive
  test job on a full run.
- A hosted queue candidate earns a successful required `ci-gate` after its
  selected jobs succeed.
