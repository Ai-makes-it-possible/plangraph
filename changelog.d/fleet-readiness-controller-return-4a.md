The fleet collector can read readiness through an explicitly selected registry
controller and request bounded observations from registered peers. Placement
publication keeps the sweep's fractional timestamp and drops disk headroom when
readiness expires while the request is being written.
The timer and receiver use the feeder's effective inventory settings. Peers can
share a pending timer reading and fall back on the same SSH connection.
