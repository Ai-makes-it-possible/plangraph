# Inline seats

Read when preparing or verifying an inline brief. The spawner injects the inline review
rules from `src/plangraph/config/role_headers.json`. Check the rendered prompt for the
inline header, complete supplied patch, applicable lesson extracts, named CI evidence,
output limit and exact closing contract. Resolve missing material before dispatch.

Include these instructions in the delivered inline brief:

> Do not run or ask for tests. Name the supplied CI evidence and say you did not run it.

Verify that wording in the rendered brief before dispatch. The inline header replaces
instructions that need tools. Inline seats open no files and use no skill tool. Validate
findings with quoted diff lines and their `file:line`. Cite the CI job names and summary
lines supplied in the brief.
Put anything the diff does not show under Unverified and never let it block. Give the
full `HEAD:` and the final `VERDICT:` even when tools are unavailable.

The header's `FILES READ: diff only` declaration identifies advisory evidence.
Require the repository seat's own evidence whenever the gate requires repository access.

