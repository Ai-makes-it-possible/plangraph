//! Check the viewport of a rendered plan page in headless Chromium.

#[cfg(unix)]
mod devtools;
#[cfg(unix)]
pub mod next;
#[cfg(unix)]
mod probe;
#[cfg(unix)]
mod server;

use std::{
    env, fs,
    io::{self, Error},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[cfg(unix)]
use std::{
    process::{Command, Stdio},
    time::Instant,
};

/// An exact CDN coordinate with repository paths and published names.
pub struct GraphLibrary {
    pub url: &'static str,
    pub file_source: &'static str,
    pub licence_source: &'static str,
    pub file: &'static str,
    pub licence: &'static str,
}

impl GraphLibrary {
    /// Pair each repository path with its published name.
    pub fn files(&self) -> [(&'static str, &'static str); 2] {
        [
            (self.file_source, self.file),
            (self.licence_source, self.licence),
        ]
    }

    /// Match the complete script element emitted by the renderer.
    pub fn cdn_tag(&self) -> String {
        format!(r#"<script defer src="{}"></script>"#, self.url)
    }
}

/// Graph libraries referenced by the renderer and published as local assets.
pub const GRAPH_LIBRARIES: [GraphLibrary; 2] = [
    GraphLibrary {
        url: "https://cdnjs.cloudflare.com/ajax/libs/cytoscape/3.34.0/cytoscape.min.js",
        file_source: "vendor/cytoscape.min.js",
        licence_source: "vendor/LICENSE.cytoscape",
        file: "cytoscape.min.js",
        licence: "LICENSE.cytoscape",
    },
    GraphLibrary {
        url: "https://cdn.jsdelivr.net/npm/elkjs@0.9.3/lib/elk.bundled.js",
        file_source: "tests/browser/assets/elk.bundled.js",
        licence_source: "tests/browser/assets/LICENSE.md",
        file: "elk.bundled.js",
        licence: "LICENSE.elkjs",
    },
];
#[cfg(unix)]
const ASSETS: [&[u8]; 2] = [
    include_bytes!("../../../vendor/cytoscape.min.js"),
    include_bytes!("../../../tests/browser/assets/elk.bundled.js"),
];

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
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir)?;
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
    let cache = playwright_cache(
        env::var_os("PLAYWRIGHT_BROWSERS_PATH").map(PathBuf::from),
        env::var_os("HOME").map(PathBuf::from),
    );
    cache
        .and_then(|path| fs::read_dir(path).ok())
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

/// Resolve the Playwright cache override or the user's standard cache directory.
fn playwright_cache(configured: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    configured
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| {
            home.filter(|path| !path.as_os_str().is_empty())
                .map(|path| path.join(".cache/ms-playwright"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Missing or empty HOME leaves no default browser cache to try.
    #[test]
    fn playwright_cache_requires_an_override_or_nonempty_home() {
        for home in [None, Some(PathBuf::new())] {
            assert_eq!(playwright_cache(None, home.clone()), None);
            assert_eq!(
                playwright_cache(Some(PathBuf::from("configured-cache")), home),
                Some(PathBuf::from("configured-cache"))
            );
        }
        assert_eq!(
            playwright_cache(Some(PathBuf::new()), Some(PathBuf::from("fixture-home"))),
            Some(PathBuf::from("fixture-home/.cache/ms-playwright"))
        );
    }
}

/// Browser launch options shared by the standalone CLI and the renderer test.
#[derive(Default)]
pub struct Options {
    pub no_sandbox: bool,
    pub timeout: Option<Duration>,
}

/// Run the page probe at the requested viewport and return one string per fault.
pub fn check(page: &Path, browser: &Path, width: u32, height: u32) -> io::Result<Vec<String>> {
    check_with_options(page, browser, width, height, &Options::default())
}

/// Serve the fixture while Chromium checks it in real time.
#[cfg(unix)]
pub fn check_with_options(
    page: &Path,
    browser: &Path,
    width: u32,
    height: u32,
    options: &Options,
) -> io::Result<Vec<String>> {
    let scratch = Scratch::new()?;
    let mut html = fs::read_to_string(page)?;
    for (library, asset) in GRAPH_LIBRARIES.iter().zip(ASSETS) {
        let tag = library.cdn_tag();
        if html.contains(&tag) {
            fs::write(scratch.path().join(library.file), asset)?;
            html = html.replace(&tag, &tag.replace(library.url, library.file));
        } else if html.contains(&format!(r#"<script defer src="lib/{}?v="#, library.file)) {
            let local = scratch.path().join("lib");
            fs::create_dir_all(&local)?;
            fs::write(local.join(library.file), asset)?;
        } else {
            return Err(Error::other(format!(
                "page does not reference {}",
                library.url
            )));
        }
    }
    if !html.contains("<head>") {
        return Err(Error::other("page is missing its head element"));
    }
    let script = format!(
        "<head><script>const probeSize = [{width},{height}];{}</script>",
        probe::SCRIPT
    );
    html = html.replacen("<head>", &script, 1);
    fs::write(scratch.path().join("index.html"), html)?;
    fs::write(
        scratch.path().join("kg-export.json"),
        r#"{"enabled":false}"#,
    )?;

    let mut server = server::Server::bind()?;
    let mut command = Command::new(browser);
    configure_browser(&mut command, scratch.path(), width, height, options);
    let mut browser = devtools::Browser::launch(&mut command)
        .map_err(|error| Error::other(format!("run Chromium {}: {error}", browser.display())))?;
    let timeout = options.timeout.unwrap_or(Duration::from_secs(60));
    let started = Instant::now();
    browser
        .devtools
        .navigate(&server.url()?, width, height, started + timeout)
        .map_err(|error| Error::other(format!("browser startup: {error}")))?;
    server.collect(
        scratch.path(),
        &browser.child,
        options
            .timeout
            .map(|limit| limit.saturating_sub(started.elapsed())),
        |input, end| browser.devtools.input(input, end),
    )
}

/// Apply the same Chromium isolation and dimensions to both page probes.
#[cfg(unix)]
fn configure_browser(
    command: &mut Command,
    scratch: &Path,
    width: u32,
    height: u32,
    options: &Options,
) {
    command.args([
        "--headless",
        "--disable-gpu",
        "--disable-background-networking",
    ]);
    if options.no_sandbox {
        command.arg("--no-sandbox");
    }
    command
        .arg(format!("--window-size={width},{height}"))
        .arg(format!(
            "--user-data-dir={}",
            scratch.join("profile").display()
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
}

/// The probe requires Chromium's Unix descriptor-based DevTools pipe.
#[cfg(not(unix))]
pub fn check_with_options(
    _page: &Path,
    _browser: &Path,
    _width: u32,
    _height: u32,
    _options: &Options,
) -> io::Result<Vec<String>> {
    Err(Error::new(
        io::ErrorKind::Unsupported,
        "the Chromium page probe requires Unix",
    ))
}
