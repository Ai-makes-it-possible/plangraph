Use cacheable Rust compiler outputs for fresh and suite builds, including fast-check preparation. Preserve incremental compilation and the private target across writer turns. Verify that a warm slot rebuilds only a changed crate and its dependents.
Preserve unchanged source timestamps when advancing a clean fast-check slot with stale Git index stat data.
