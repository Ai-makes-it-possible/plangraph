//! Check an opened React project after the layout is ready.

use super::{Options, Scratch, devtools::Browser, server::Server};
use std::{
    fs, io,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const PROBE: &str = r#"
(async () => {
  const pause = () => new Promise(resolve => setTimeout(resolve, 50));
  const deadline = performance.now() + 12000;
  const faults = [];
  let opened = false;
  let view;
  let nodes = [];
  while (performance.now() < deadline) {
    const button = [...document.querySelectorAll("button")].find(b => b.textContent.trim() === "Show graph");
    if (button && !opened) {
      opened = true;
      button.click();
    }
    view = document.querySelector('[data-testid="graph"][data-ready]:not([data-pending])');
    if (view) nodes = [...view.querySelectorAll(".react-flow__node")];
    if (nodes.length) break;
    await pause();
  }
  if (!view || !nodes.length) return ["opened project has no ready graph with nodes"];
  // Fit changes the camera over several frames after the scene first becomes ready.
  const viewport = view.querySelector(".react-flow__viewport");
  let prior = "";
  let stable = 0;
  while (stable < 4 && performance.now() < deadline) {
    await pause();
    const matrix = getComputedStyle(viewport).transform;
    stable = matrix === prior ? stable + 1 : 0;
    prior = matrix;
  }
  if (stable < 4) return ["opened project camera did not settle"];
  const area = view.getBoundingClientRect();
  if (area.width <= 0 || area.height <= 0) faults.push("graph viewport is empty");
  if (document.documentElement.scrollWidth > innerWidth + 1) faults.push("page scrolls sideways");
  for (const node of nodes) {
    const b = node.getBoundingClientRect();
    if (b.width < 8 || b.height < 8 || b.left < area.left - 1 || b.top < area.top - 1 ||
        b.right > area.right + 1 || b.bottom > area.bottom + 1 ||
        b.left < -1 || b.right > innerWidth + 1 || b.top < -1 || b.bottom > innerHeight + 1) {
      faults.push("project node outside the visible graph or too small: " + node.dataset.id);
    }
  }
  return faults;
})()
"#;

/// Stage browser data without carrying source permissions into the scratch folder.
fn stage_data(source: &Path, destination: &Path) -> io::Result<()> {
    fs::write(destination, fs::read(source)?)
}

/// A built page and generated data, or the read-only deployment URL.
pub enum Page<'a> {
    Fixture {
        dist: &'a Path,
        plan: &'a Path,
        groups: &'a Path,
    },
    Deployed(&'a str),
}

/// Validate the deployed URL and serialize it as Chromium will see it.
fn deployed_url(base: &str) -> io::Result<url::Url> {
    let invalid = || io::Error::other("use a credential-free https URL ending in /next/");
    let url = url::Url::parse(base).map_err(|_| invalid())?;
    if !base.starts_with("https://")
        || !base.ends_with("/next/")
        || base.contains(['?', '#', '@'])
        || !url.path().ends_with("/next/")
    {
        return Err(invalid());
    }
    Ok(url)
}

/// Use the same browser, exact viewports and process cleanup for both generations.
pub fn check(
    page: Page<'_>,
    executable: &Path,
    project: &str,
    width: u32,
    height: u32,
    options: &Options,
) -> io::Result<Vec<String>> {
    let mut route = String::new();
    for byte in project.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            route.push(char::from(byte));
        } else {
            use std::fmt::Write;
            write!(route, "%{byte:02X}").expect("write to String");
        }
    }
    let timeout = options.timeout.unwrap_or(Duration::from_secs(15));
    let scratch = Scratch::new()?;
    let mut command = Command::new(executable);
    super::configure_browser(&mut command, scratch.path(), width, height, options);
    let mut browser = Browser::launch(&mut command).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("run Chromium {}: {error}", executable.display()),
        )
    })?;
    let end = Instant::now() + timeout;
    let url = |base: &str| format!("{base}#/project/{route}");
    match page {
        Page::Fixture { dist, plan, groups } => {
            let mut server = Server::bind()?;
            let root = scratch.path();
            stage_data(plan, &root.join("plan.json"))?;
            stage_data(groups, &root.join("groups.json"))?;
            let html = fs::read_to_string(dist.join("index.html"))?;
            let probe = format!(
                "<script>window.addEventListener('DOMContentLoaded', () => {{ {PROBE}.then(faults => fetch('result', {{method:'POST',body:JSON.stringify(faults)}})); }});</script>"
            );
            let page = html.replacen("</head>", &format!("{probe}</head>"), 1);
            if page == html {
                return Err(io::Error::other("built page has no closing head"));
            }
            fs::write(root.join("index.html"), page)?;
            fs::create_dir(root.join("assets"))?;
            for entry in fs::read_dir(dist.join("assets"))? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    stage_data(&entry.path(), &root.join("assets").join(entry.file_name()))?;
                }
            }
            browser
                .devtools
                .navigate(&url(&server.next_url()?), width, height, end)?;
            server.collect(
                root,
                &browser.child,
                Some(end.saturating_duration_since(Instant::now())),
                |_, _| {
                    Err(io::Error::other(
                        "unexpected input request in the React probe",
                    ))
                },
            )
        }
        Page::Deployed(base) => {
            let base = deployed_url(base)?;
            browser
                .devtools
                .navigate(&url(base.as_str()), width, height, end)?;
            browser.devtools.evaluate_when_loaded(&base, PROBE, end)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real Chromium probe accepts an in-view project and rejects an off-screen node.
    #[test]
    #[ignore = "requires Playwright Chromium headless shell"]
    fn react_probe_fails_if_an_opened_project_is_outside() {
        let scratch = Scratch::new().unwrap();
        let dist = scratch.path();
        fs::create_dir(dist.join("assets")).unwrap();
        let plan = dist.join("plan.json");
        let groups = dist.join("groups.json");
        fs::write(&plan, "{}").unwrap();
        fs::write(&groups, "{}").unwrap();
        let browser = crate::browser(None).unwrap();
        let options = Options {
            no_sandbox: true,
            timeout: Some(Duration::from_secs(15)),
        };
        for (width, height) in [(1600, 1000), (1024, 768), (390, 844)] {
            for left in [20, width + 20] {
                let html = format!(
                    r#"<html><head></head><body>
                  <div data-testid="graph" data-ready="yes" style="position:relative;width:90vw;height:80vh">
                    <div class="react-flow__viewport">
                      <div class="react-flow__node" data-id="demo" style="position:absolute;left:{left}px;width:80px;height:44px">Demo</div>
                    </div>
                  </div></body></html>"#
                );
                fs::write(dist.join("index.html"), html).unwrap();
                let faults = check(
                    Page::Fixture {
                        dist,
                        plan: &plan,
                        groups: &groups,
                    },
                    &browser,
                    "demo",
                    width,
                    height,
                    &options,
                )
                .unwrap();
                if left < width {
                    assert!(faults.is_empty(), "{width}x{height}: {faults:?}");
                } else {
                    assert!(
                        faults
                            .iter()
                            .any(|fault| fault.contains("outside the visible graph")),
                        "{width}x{height}: {faults:?}"
                    );
                }
            }
        }
    }

    /// The deployed check compares the same URL serialization as the browser.
    #[test]
    fn deployed_url_normalizes_host_and_default_port() {
        let base = deployed_url("https://EXAMPLE.invalid:443/next/").unwrap();
        assert_eq!(base.as_str(), "https://example.invalid/next/");
        assert!(deployed_url("https://owner@example.invalid/next/").is_err());
        assert!(deployed_url("https://example.invalid/other/").is_err());
    }
}
