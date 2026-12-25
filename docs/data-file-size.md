# File size cap of a data repository

`pg-policy --check-data-file-size --repo DIR --base REV --head REV` holds the
committed files below `router/` of a data repository to 800 lines (rule 0.2b,
D-6507). Every text blob counts, vendored files, JSON, lock files and SVG
included; a file with a NUL byte in its first 8192 bytes is binary. Lines are
counted as the product file-size check counts them.

`.filesize-baseline` records the files that are still above the cap, one
`router/PATH LINES` row each; `#` starts a comment. It may only shrink:

- a row holds the file's exact line count, so a shrunk file is recorded again;
- a file above its base count, a new row and a renamed file are refused;
- a row whose file is gone or at most 800 lines is removed;
- the first baseline may record what is over the cap in the base.

The command prints each refusal and exits nonzero, also when a revision or a
file cannot be read. The data repository has to call it from its own CI with
a pinned plangraph checkout.
