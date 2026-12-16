Native writer review fixes require a clean worktree at the reviewed head and record
turn completion before making the resulting head eligible for review or publication.

Restore writer relaunch after a crash leaves the reviewed head clean and unchanged.
Hold incomplete fix output for recovery and release the fix receipt when the
replacement turn completes cleanly.
