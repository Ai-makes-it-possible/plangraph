use std::{env, path::PathBuf, process::ExitCode};

/// Parse the standalone check's arguments and run the browser.
fn run() -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut page = None;
    let mut browser = None;
    let (mut dist, mut deployed, mut plan, mut groups, mut project) =
        (None, None, None, None, None);
    let (mut width, mut height) = (1600, 1000);
    let mut options = pg_page_check::Options::default();
    let mut args = env::args_os().skip(1);
    while let Some(flag) = args.next() {
        if flag == "--no-sandbox" {
            options.no_sandbox = true;
            continue;
        }
        let value = args.next().ok_or("missing option value")?;
        match flag.to_str() {
            Some("--page") => page = Some(PathBuf::from(value)),
            Some("--next-dir") => dist = Some(PathBuf::from(value)),
            Some("--next-url") => deployed = Some(value.into_string().map_err(|_| "invalid URL")?),
            Some("--plan") => plan = Some(PathBuf::from(value)),
            Some("--groups") => groups = Some(PathBuf::from(value)),
            Some("--project") => {
                project = Some(value.into_string().map_err(|_| "invalid project")?)
            }
            Some("--browser") => browser = Some(PathBuf::from(value)),
            Some("--width") => width = value.to_str().ok_or("invalid width")?.parse()?,
            Some("--timeout-s") => {
                let seconds = value.to_str().ok_or("invalid timeout")?.parse()?;
                if seconds == 0 {
                    return Err("timeout must be positive".into());
                }
                options.timeout = Some(std::time::Duration::from_secs(seconds));
            }
            Some("--height") => height = value.to_str().ok_or("invalid height")?.parse()?,
            _ => return Err(format!("unknown option: {}", flag.to_string_lossy()).into()),
        }
    }
    if width == 0 || height == 0 {
        return Err("viewport dimensions must be positive".into());
    }
    #[cfg(unix)]
    match (page.as_deref(), dist.as_deref(), deployed.as_deref(), plan.as_deref(), groups.as_deref(), project.as_deref()) {
        (None, Some(dist), None, Some(plan), Some(groups), Some(project)) if !project.is_empty() => {
            return Ok(pg_page_check::next::check(pg_page_check::next::Page::Fixture { dist, plan, groups },
                &pg_page_check::browser(browser)?, project, width, height, &options)?);
        }
        (None, None, Some(url), None, None, Some(project)) if !project.is_empty() => {
            return Ok(pg_page_check::next::check(pg_page_check::next::Page::Deployed(url),
                &pg_page_check::browser(browser)?, project, width, height, &options)?);
        }
        (Some(_), None, None, None, None, None) => {}
        _ => return Err("usage: pg-page-check (--page FILE | --next-dir DIR --plan FILE --groups FILE --project NAME | --next-url URL --project NAME) [--browser PATH] [--width PX] [--height PX] [--no-sandbox] [--timeout-s N]".into()),
    }
    #[cfg(not(unix))]
    let _ = (dist, deployed, plan, groups, project);
    let page = page.ok_or("usage: pg-page-check --page FILE [--browser PATH] [--width PX] [--height PX] [--no-sandbox] [--timeout-s N]")?;
    Ok(pg_page_check::check_with_options(
        &page,
        &pg_page_check::browser(browser)?,
        width,
        height,
        &options,
    )?)
}

/// Exit unsuccessfully if the browser reports any fault.
fn main() -> ExitCode {
    let faults = run().unwrap_or_else(|error| vec![error.to_string()]);
    for fault in &faults {
        eprintln!("{}", fault.replace(['\r', '\n'], " "));
    }
    ExitCode::from(u8::from(!faults.is_empty()))
}
