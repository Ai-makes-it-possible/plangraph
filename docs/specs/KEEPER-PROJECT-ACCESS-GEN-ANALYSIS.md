# KEEPER-PROJECT-ACCESS-GEN-ANALYSIS

- plan_source. D-7370 follow-up assignment supplied by attended-impl-1104 for sb22x-1102. SHA-256 7659c006fefa77984357e59e880159355ddbbb710f9846e03151b0a767a56a45
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. c3712deb82bee93087df7631a8ece504696a8b59fcbe39a75fc112181ce5d46a
- tree SHA-256. 61319267d665de89976ca9b0eb613261b5ec076a9dc165e13c990e397da1b567
- evidence_after_deploy. Capture the workstation whoami result, a successful define preview, the grant event sequence, and the old identity’s refused whoami after revocation. Keep authentication material and local configuration out of the receipt.
- spec format. typed-facts

## Objective

Give the dedicated session principal read and define/edit access to the assigned project and retire the interim controller after workstation verification.

## Decision sources

The fix brief assigns the named workstation session access to its target project. Use the three exact values from that private handoff for `SESSION_PRINCIPAL`, `TARGET_PROJECT` and `INTERIM_PRINCIPAL`. Resolve them from the handoff before touching access. Require `plangraph:KEEPER-PRINCIPAL-PROJECT-SCOPE-EDIT` done and deployed before making live changes. The owner’s required proof is readback and one definition check. Grant the least rights for those checks, `read` and `define_edit`. Any extra right requires a separate grant.

## State and ownership

Use the dedicated active L1 principal `SESSION_PRINCIPAL` bound to the session’s configured private profile on its workstation. If provisioning is necessary, the authorized Keeper operator uses the existing principal provisioning workflow with an empty legacy project list, and checks the identity is dedicated before granting. Read back the new grant from the workstation using that identity. If the principal already exists, verify its role, owner and effective rights before making any change. Leave the old controller available while the new checks are pending. The operator revokes it only after the new checks pass and any old controller work is confirmed drained or handed off.

## Call paths

- E1. The router runs `plangraph keeper --as router project-access grant SESSION_PRINCIPAL TARGET_PROJECT --rights read,define_edit`. From the assigned workstation, run `plangraph keeper --as PROFILE --json whoami` and `plangraph keeper --as PROFILE define --check --file FILE`. Use an otherwise valid disposable definition for `TARGET_PROJECT`. Record the principal, role, effective rights and passing preview, with no item created.
- E2. After that evidence is recorded, the authorized operator runs `pg admin revoke INTERIM_PRINCIPAL` through the existing admin workflow and confirms its former profile receives `401 forbidden` on whoami. Capture the result without retaining access material. Read the replacement identity once more if the old refusal is ambiguous.

## Reuse

Use the existing private role-profile resolver and native define-check path at `rust/plangraph-cli/src/site/keeper_as.rs::plan` and `rust/plangraph-cli/src/keeper_define.rs::run`. Principal revocation is the existing `src/plangraph/keeper/cli_admin.py::_cmd_revoke` and `src/plangraph/keeper/auth.py::revoke` path.

## Tests

This is a live acceptance item. The prerequisite supplies the Rust regression suite. Keep the workstation and privilege checks in the receipt, including the granted event sequence and the two identities’ readback results.

## Non-goals

No application implementation, project-wide role changes, broader grant, or actual item creation is required. The workstation profile stays in private site configuration.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The assigned workstation identity sees exactly read and define/edit on the target project and its define preview succeeds. | judged: workstation identity and live rollout / matching authorized principal and non-mutating preview / whoami and define preview receipt |
| B2 | E2 | The interim principal is inactive after the successful handover. | judged: operator revocation / old whoami is refused after B1 / ordered command result and refusal receipt |

Write `docs/keeper/gen-analysis-access-receipt.tsv` as a five-line TSV with header `step result detail` and tab-separated fields. Record the scope event sequence on the grant row. Record the results only after comparing the actual principal names and project with the private handoff. Use the following receipt check.

```sh
awk -F '\t' 'NR==1 && $0=="step\tresult\tdetail" { ok++ } NR==2 && $1=="grant" && $2=="pass" && $3~/^[1-9][0-9]*$/ { ok++ } NR==3 && $0=="whoami\tpass\tl1 read,define_edit" { ok++ } NR==4 && $0=="define-check\tpass\tno-items-created" { ok++ } NR==5 && $0=="revoke\tpass\t401" { ok++ } END { exit !(NR==5 && ok==5) }' docs/keeper/gen-analysis-access-receipt.tsv
```

Keep actual command outputs, the verified principal and project names, and approvals in the private execution record. The public receipt uses the fixed labels only.
