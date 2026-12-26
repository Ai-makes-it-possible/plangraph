//! The spec of `WEB-NEXT-SETTINGS` is a packet the renderer accepts for a writer brief.

use std::{path::Path, process::Command};

#[test]
fn the_settings_spec_packet_renders_for_dispatch() {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(checkout)
        .args(["spec", "render", "plangraph:WEB-NEXT-SETTINGS", "--strict"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
