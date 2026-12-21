# Host sync timer runs the canary first

The user systemd service runs `plangraph host-sync run` and reads the default
`plangraph/host-sync.json` policy under the user's configuration directory.
Every non-canary cycle must verify the configured canary's healthy receipt for
the fetched candidate revision before installing it. The canary itself may
install after the other release checks pass.

The shared rollout preflight performs the check before release publication.
A missing receipt, a receipt for an older candidate, or mismatched receipt
contents defer installation and leave the checkout and binaries in service.
After the canary publishes the matching receipt, the next timer cycle may
install the candidate and publish its own healthy receipt.

`timer_waits_for_exact_canary_receipt_on_each_follower` uses the shipped service's
command and the default policy location on two follower hosts.
