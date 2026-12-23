- Add Keeper deployment-state storage and read paths. An authorized named merge
  close records verified delivery as done, with the install duties tracked separately.
- Keep host scopes from later train edits to newly added binaries, and report
  why a read profile falls back to a separate Python process.
- Close the Keeper connection after a `POST` answered before its body was read, so
  the next request on a reused connection gets its JSON answer.
