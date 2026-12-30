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
named `plangraph-denial-probe` supplies the marker in place of the default
location. Keep this probe policy in a separate public file selected only for
the command until the shared site parser accepts the sandbox section.

The profile covers the whole default and XDG Plangraph config directories,
known Keeper paths, the files named by `PG_CONFIG` and `PG_TOKEN_FILE`, Keeper
principal file paths from the selected policy, and the default and effective
Codex authentication paths. It includes the original and canonical forms of
configured paths. Relative launch paths, including `CODEX_HOME`, resolve from
the selected checkout. The child receives the marker and a separate readable
control as probe input.

Exit zero and `CONFIG-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED` record
the marker denial, the successful control read, and the unchanged marker
outside the sandbox. A missing marker, unresolved policy, failed sandbox, or
failed observation gives a nonzero exit. Clean up the marker and its directory
after recording the result.

Runtime writer integration and approved-host proof of authenticated SSH
transport under the profile are separate follow-up work.
