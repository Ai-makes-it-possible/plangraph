- The CI base-policy fetcher searches up to ten unchanged first-parent ancestors for a published
  policy or, for a merge run, a verified queue hand-over. The search and retrieval share one
  60-second limit and log the source run, commit, and distance.
