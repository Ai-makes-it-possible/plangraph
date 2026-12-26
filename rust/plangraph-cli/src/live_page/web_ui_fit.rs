//! Use the prebuilt viewport checker to load the built SPA in the same jail as Playwright.

use super::{in_jail, proof_dir, Jail};
use std::path::Path;

/// Check the generated project at the three required viewports.
pub(super) fn check(jail: &mut Jail) -> Result<(), String> {
    let tools = proof_dir("PLANGRAPH_UI_TOOLS")?;
    let fixture = proof_dir("PLANGRAPH_UI_FIXTURE")?;
    let dist = jail.work.join("dist");
    let plan = fixture.join("plan.json");
    let groups = fixture.join("groups.json");
    let binary = tools.join("pg-page-check");
    jail.extra.readable.extend([tools, fixture]);
    let input = |path: &Path| {
        path.to_str()
            .map(str::to_owned)
            .ok_or("non-UTF-8 fixture path")
    };
    let (dist, plan, groups) = (input(&dist)?, input(&plan)?, input(&groups)?);
    for (width, height) in [("1600", "1000"), ("1024", "768"), ("390", "844")] {
        in_jail(
            jail,
            false,
            &binary,
            &[
                "--next-dir",
                &dist,
                "--plan",
                &plan,
                "--groups",
                &groups,
                "--project",
                "example",
                "--width",
                width,
                "--height",
                height,
                "--no-sandbox",
                "--timeout-s",
                "15",
            ],
        )?;
    }
    Ok(())
}
