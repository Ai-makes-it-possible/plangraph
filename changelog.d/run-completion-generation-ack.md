Add Rust fleet bus transport for signed completion events and generation-bound
session receipts. Settlement verifies the admitted session's Ed25519 proof and
keeps transport confirmation separate from the durable inbox effect.
