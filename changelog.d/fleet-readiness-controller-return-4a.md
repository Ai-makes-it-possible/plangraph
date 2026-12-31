The fleet collector can read host-ready evidence through a registered controller.
A controller that shares only a short label with a worker that has no qualified
name is proven distinct by comparing machine identities, and refused when they
are equal or unreadable. Qualified local aliases distinguish same-label controller endpoints across
domains, including on workers without an explicit SSH target. The collector
compares numeric addresses in canonical form and refuses ambiguous IPv4
spellings and controller destinations under `.localhost`.
Placement publication preserves the sweep's fractional timestamp and withholds
disk headroom when readiness expires before the request is published.
