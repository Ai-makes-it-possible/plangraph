The release of a host with the `keeper` role always builds, installs and checks `pg-keeper-backup`, so its systemd unit no longer runs an old program; `with_keeper_backup: false` is refused there.
