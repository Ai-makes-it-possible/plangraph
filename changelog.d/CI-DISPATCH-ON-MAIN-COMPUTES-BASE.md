- Tests dispatched on main compute the comparison base from the dispatched commit’s first parent. The selector publishes every explicit base, including an empty one. The merge-queue regression verifies fresh full coverage by running the selector.

- Use the dispatched main commit’s first parent in range guards and preserve the separate refusal check when selection cannot resolve a base.
