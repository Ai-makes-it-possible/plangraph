Native Keeper migration and rehearsal use a dedicated backup login and verify
an isolated restore. Apply checks the login before changing the schema, allows
180 seconds for startup verification and reports any startup failure after commit.
