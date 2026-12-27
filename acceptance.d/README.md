# Acceptance checks

One reviewed TOML file per item defines the programmatic checks for its done
criteria. Name the file after the unqualified item ID and put the canonical
Keeper key inside. The file may land in a later change.

```toml
key = "example:CHECK-READY"

[[checks]]
point = "The report lists every active worker"
test = { file = "rust/example/tests/report.rs", name = "lists_active_workers" }

[[checks]]
point = "The release reports ready"
live = { command = ["example-probe", "ready"], expected = "ready\n", timeout_secs = 10, computers = ["node-a"] }
```

Use `plangraph close-proof points KEY` to get the current words from Keeper.
Terminal punctuation and semicolons delimit points. A `By test:` or `Live:`
marker applies to the following points. The merge, CI and independent review
points use the landing evidence.

Specify one check per point. Test checks name the repository-relative source file
and case on main. Keeper requires a passing case in the report of the merge run
or a green run of main that contains the merge and exercises the current test
source. CI runs `plangraph close-proof validate-acceptance .` to check the TOML,
test declarations and deployed program names. Live checks use the deployed binary
name. Host-sync resolves the platform executable suffix. Use literal argv and
exact stdout, including a final newline if the program writes one. Use a timeout
from 1 to 300 seconds. Each computer needs its own current result.

Host-sync reads the plan from the activated Git revision. A command starts only
when its executable matches a current release artifact. The watch records the
three possible answers in that computer's private `chain/install.json` under
the writer run. The controller imports each computer's receipt independently.
The manual `close-proof run` reads the current item and refuses a declaration
whose points are absent or have changed.
The acceptance file must contain only public values. Output and arguments that
require redaction cannot produce a passing result.
