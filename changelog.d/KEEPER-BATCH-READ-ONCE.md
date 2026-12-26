The native Keeper reuses a committed graph across a write batch and refreshes affected rows after intervening commits and batch writes.
The first oversight check and slice creates reuse the prefetched graph, and the daemon binds batch handling before it starts serving requests.
Keeper confirms a prefetched oversight refusal against current rows before recording a denial.
