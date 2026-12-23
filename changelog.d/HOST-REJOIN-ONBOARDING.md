The `host-setup` skill takes a bare Windows (WSL2) or Linux computer to a registered placement host: owner steps in two blocks, phases with check and proof lines, registration, token creation, probes, host loss and removal.

The `host-setup` skill covers a shared Windows PC: restart as its own step, WSL at priority `Idle`, a keep-alive task from boot without a stored password, SSH and Tailscale inside Ubuntu with packet rules, and `umask 022` for readiness.
