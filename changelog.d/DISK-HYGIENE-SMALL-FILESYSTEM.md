`pg-disk-hygiene` no longer reports a small filesystem such as a memory-backed `/tmp` as full for ever: an absolute limit counts only up to half of the size of the filesystem.
