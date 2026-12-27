# Keeper deployment

Train deployment runs the protected `plangraph-keeper.service` switch. Set
`PG_KEEPER_DEPLOY_CONFIG` or install `keeper-deploy.json` in the host’s
Plangraph configuration directory. The candidate checkout must match the
train’s landed revision.

The deploy renders `PG_LANDING_HOSTS` into the candidate drop-in from
the Keeper unit named by the candidate manifest. Train deployment requires
that declaration. The default registry is
`~/.config/plangraph/hosts.json`. The site setting `paths.hosts` or the
deployment's `PG_LANDING_HOSTS` can select the registry used on that host.
Keep the canonical host IDs, local aliases, and checkout entries used by
`plangraph host-sync --release-receipts` in that registry. Scheduled
merge-close checks each required release revision against the warmed
default-branch history before recording host-sync deploy evidence and closing
an eligible item.

Use `plangraph keeper-restart --deploy CONFIG` for a same-schema Keeper and
spawner drop-in switch. The JSON config names absolute `previous_checkout`,
`checkout`, `drop_in`, `candidate_drop_in` and `client` paths, plus the
`spawner_service`, `claim_role`, dedicated `probe_item`, `close_role`,
`close_item` and `decision`. Set `decisions_path` relative to the optional
absolute `decisions_repo`. Otherwise it is read from the candidate’s origin.
The deployment checks for an unchanged schema and uses the unscoped
`close_role` profile to check a live Keeper snapshot for active claim leases
before replacing the drop-in. It checks again after the unit reload,
immediately before restarting the candidate. If the second check fails,
the deploy restores and reloads the previous configuration. For a native Keeper,
it verifies that the next start will use the saved executable while the current
process continues to serve.

After restarting both services, the smoke step claims and releases the probe
item, reads the origin decisions document, and asks Keeper to preview
`close-merged --from-open`. These probes share a 60-second deadline. After they
pass, the smoke step has 30 seconds to check the user journal for
`keeper: native merge refresh installed` and verify the invocation is still current.
A missing record fails with `keeper_native_refresh_missing`.
A failed step restores the previous drop-in and restarts the previous deployment
even when the candidate is unavailable or the probe still holds its lease.
For the fixed native launcher, the deploy saves the running executable from
`/proc/<MainPID>/exe`, verifies its digest, and retains its actual arguments.
Rollback installs an override in the Keeper drop-in directory and verifies the
restored process against the saved digest. A successful later deploy removes
the rollback override and its saved executable.
A schema change requires the protected migration command.
