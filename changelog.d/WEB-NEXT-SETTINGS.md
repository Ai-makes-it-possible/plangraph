### Added

- A page Settings in the web interface: each listed setting with its value, default, source file and line, computers and projects, and whether the running service uses it. `plangraph settings-export` writes `settings.json` at each publication; `configuration/settings-page.toml` names each setting once.
- The web interface has a menu entry Settings, a page that groups these by subject, has a search, and marks what differs from its file.
- The settings read the scheduled dry feeder's record and this computer's profile in the trusted checkout, name the computer a running value was read on, and account for every configuration file.
- The published agent list names each agent's `role`; the model rows are made from it.
- `settings.json` passes the same mask of private words and secrets as `agents.json`. Without a readable word list none is published and the earlier ones are removed.
- The settings of the whole model registry are listed, with the spawner's limits and the review policy; each installed file is read where its service reads it, computer names are compared as the feeder compares them, and a dry or held feeder tick is said as such.
- Settings names the public repositories from the installed host registry and shows unset limits reported by the feeder. Its heading is available without the data file, and a failed publication withdraws kept settings if it has lost the private word list.

### Fixed

- Settings shows whether the readers file is set and keeps reader logins private. A failed process scan leaves model coverage unknown when no model is known.
