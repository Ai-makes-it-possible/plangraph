# Retry transient busy executables during host deployment

Plan source is `plangraph:DEPLOY-HOST-CHECK-ETXTBSY-FLAKE` at base `52da81297`.

`land/deploy_host.rs::RealSys::run` invokes `git` and `host-sync` during binary install and readback. Reuse the worker-core bounded ETXTBSY retry at both the direct and bundled host-sync command paths. Release publication already stages and atomically renames the executable through `host_sync_release/build.rs::publish`; retry covers write descriptors briefly held during execution.

Drive install through `deploy_host_check.rs` with a concurrent writer holding the fixture executable open during startup. Verify install and readback, run that regression 200 times under parallel load, and pass the integration target.
