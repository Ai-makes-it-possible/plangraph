# CI jobs no runner takes

## Runner waiting

`plangraph runner waiting` reads every repository of the owners in `[ci_waiting] owners`
of the [site file](site-config.md) that is not archived. It prints one line per case:

```
<owner/repository> <workflow file> <labels, comma separated> <age in minutes, or ->
```

A case is one repository, workflow file and label set:

- a queued job of a queued or running run that was created more than 60 minutes ago. The
  line carries its age.
- an active workflow of the default branch whose `runs-on` names a label of our own runners
  that no online runner of the repository carries. Runners of the repository and of its
  organisation count; with a runner group only the runners of that group count. The line
  has no age while no job waits.

A label set of GitHub's runners (`ubuntu-*`, `windows-*`, `macos-*`) is never a case of
the second kind. `runs-on` is resolved for a literal, a list, `{group, labels}`,
`vars.X`, `fromJSON(vars.X)`, a literal matrix list and `C && A || 'B'`. A matrix with
`include` or `exclude`, or with more than 256 combinations, is not resolved. A job whose `if`
is false with the current variables is switched off. Every other form is printed as
`<owner/repository> <workflow file> unknown -` and counted in a last line `unknown: N`;
it is never treated as good. So is an active workflow that the default branch does not hold.

A waiting job that asks for a runner group and no label is the case of that group.

Exit 2 when something cannot be read (each is named, and also when the owner list is empty
or an owner has no repository listed), else 1 when there is a case, else 0.

The command reads only. The token of the GitHub CLI needs to read the repositories, their
Actions runs, variables and runners, and the runners of the organisation.

## Waiting job findings

The oversight check `ci.waiting` runs the same reads every hour. A case that two runs in
a row see opens one finding for the overseer; later runs add to that finding instead of
opening another. A repository that cannot be read keeps the findings of earlier runs open
and is reported as unread.
