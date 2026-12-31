# Native writer credential read readiness

`pg-host-readiness --credential-probe` checks a proposed native Codex writer
permissions profile. The command runs a bounded, model-free Codex sandbox
child in the selected Git checkout. Ordinary writer launches and package readiness
continue to use the existing workspace-write profile.

Use a disposable file named `plangraph-denial-probe/marker` under the account's
`.config/plangraph` directory. Its entire contents must be the line
`plangraph disposable read-denial marker` followed by a newline. Keep scratch
outside the denied directory.

Run the command on an approved host.

```sh
PLANGRAPH_NATIVE_WRITER_READ_DENIAL=1 pg-host-readiness --credential-probe \
  --project "$checkout" --codex "$codex" --scratch-root "$scratch"
```

The probe also accepts a public site policy selected for this invocation with
`PLANGRAPH_SITE_CONFIG`. A relative setting follows the invocation directory.
The default is `~/.config/plangraph/site.toml`. The default file may be absent.
An explicitly selected source or an existing default link must resolve and be
readable. The following settings add a disposable directory boundary.

```toml
[sandbox]
additional_read_bans = ["~/plangraph-denial-probe"]
```

Additional paths must be absolute or start with `~/`. A configured directory
named `plangraph-denial-probe` outside the default marker location supplies
a supplemental marker with the same contents. The config marker is required
for every invocation. Keep this probe policy in a separate public file selected
only for the command until the shared site parser accepts the sandbox section.

The probe refuses a deny rule below the config directory if it covers the
required marker, including through an alias. The marker must exercise the
config-directory boundary.

The profile covers the whole default and XDG Plangraph config directories,
known Keeper paths, the files named by `PG_CONFIG` and `PG_TOKEN_FILE`, Keeper
principal file paths from the selected policy, and the default and effective
Codex authentication paths. It includes the original and resolved canonical
forms. For a Keeper principal declared by an absolute path without `..`, a
permission-denied metadata lookup retains the declared path. Use the direct path
for principals under private account directories.

Relative launch paths, including `CODEX_HOME`, resolve from the selected
checkout. The launcher uses the worker check environment allowlist and supplies
the selected home and Codex home. The child receives paths to the markers and a
separate readable control.

`CONFIG-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED` records an explicit
permission denial inside the config boundary. A configured supplemental
marker has its own `SUPPLEMENTAL-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED`
line. Exit zero requires every configured observation and stable host-side
file identities and contents. An absent marker inside the sandbox is
unsupported evidence and exits nonzero. A profile rejection or a launcher
that cannot supply the witness also exits nonzero. Clean up the disposable
markers after recording the result.

The Linux test fixture uses the existing CI Landlock helper to exercise real
permission denials against synthetic files. The approved-host run supplies
the evidence for the installed Codex profile.

Runtime writer integration and approved-host proof of authenticated SSH
transport under the profile are separate follow-up work.
