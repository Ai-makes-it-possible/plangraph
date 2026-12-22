//! Check the viewport of a rendered plan page in headless Chromium.

mod probe;

use std::{
    env, fs,
    io::{self, Error},
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const LIBRARIES: [(&str, &str); 2] = [
    (
        "https://cdnjs.cloudflare.com/ajax/libs/cytoscape/3.34.0/cytoscape.min.js",
        "vendor/cytoscape.min.js",
    ),
    (
        "https://cdn.jsdelivr.net/npm/elkjs@0.9.3/lib/elk.bundled.js",
        "tests/browser/assets/elk.bundled.js",
    ),
];
const RESULT_START: &str = r#"<script id="pg-page-check-result" type="application/json">"#;

/// A temporary directory removed even when a check fails.
pub struct Scratch(PathBuf);

impl Scratch {
    /// Claim a unique directory for the rendered page or fixture.
    pub fn new() -> io::Result<Self> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(Error::other)?;
        let dir = env::temp_dir().join(format!(
            "pg-page-check-{}-{}",
            std::process::id(),
            now.as_nanos()
        ));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }

    /// Return the scratch directory.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Find the requested browser or the newest installed Playwright headless shell.
pub fn browser(explicit: Option<PathBuf>) -> io::Result<PathBuf> {
    if let Some(path) = explicit.or_else(|| env::var_os("PLANGRAPH_BROWSER").map(PathBuf::from)) {
        return Ok(path);
    }
    let cache = env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".cache/ms-playwright");
    fs::read_dir(cache)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let version: u64 = name
                .to_str()?
                .strip_prefix("chromium_headless_shell-")?
                .parse()
                .ok()?;
            let path = fs::read_dir(entry.path()).ok()?.flatten().find_map(|dir| {
                let path = dir.path();
                ["chrome-headless-shell", "headless_shell"]
                    .iter()
                    .map(|name| path.join(name))
                    .find(|p| p.is_file())
            })?;
            Some((version, path))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, path)| path)
        .ok_or_else(|| {
            Error::other(
                "Chromium headless shell is required. Use --browser PATH or PLANGRAPH_BROWSER.",
            )
        })
}

/// Run the page probe at the requested viewport and return one string per fault.
pub fn check(page: &Path, browser: &Path, width: u32, height: u32) -> io::Result<Vec<String>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = Scratch::new()?;
    let mut html = fs::read_to_string(page)?;
    for (url, asset) in LIBRARIES {
        if !html.contains(url) {
            return Err(Error::other(format!("page does not reference {url}")));
        }
        let name = Path::new(asset).file_name().expect("library name");
        fs::copy(root.join(asset), scratch.path().join(name))?;
        html = html.replace(url, &name.to_string_lossy());
    }
    html = html.replacen(
        "<head>",
        &format!("<head><script>{}</script>", probe::SCRIPT),
        1,
    );
    let page = scratch.path().join("index.html");
    fs::write(&page, html)?;
    fs::write(
        scratch.path().join("kg-export.json"),
        r#"{"enabled":false}"#,
    )?;
    let output = Command::new(browser)
        .args([
            "--headless",
            "--disable-gpu",
            "--allow-file-access-from-files",
            "--run-all-compositor-stages-before-draw",
            "--virtual-time-budget=15000",
            "--dump-dom",
        ])
        .arg(format!("--window-size={width},{height}"))
        .arg(format!(
            "--user-data-dir={}",
            scratch.path().join("profile").display()
        ))
        .arg(format!("file://{}", page.display()))
        .output()
        .map_err(|error| Error::other(format!("run Chromium {}: {error}", browser.display())))?;
    let dom = String::from_utf8_lossy(&output.stdout);
    let json = dom
        .split_once(RESULT_START)
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .map(|(json, _)| json)
        .ok_or_else(|| {
            Error::other(format!(
                "browser probe did not finish ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        })?;
    serde_json::from_str(json).map_err(Error::other)
}
