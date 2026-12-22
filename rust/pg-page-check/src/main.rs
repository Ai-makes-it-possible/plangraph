use std::{env, path::PathBuf, process::ExitCode};

/// Parse the standalone check's arguments and run the browser.
fn run() -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut page = None;
    let mut browser = None;
    let (mut width, mut height) = (1600, 1000);
    let mut args = env::args_os().skip(1);
    while let Some(flag) = args.next() {
        let value = args.next().ok_or("missing option value")?;
        match flag.to_str() {
            Some("--page") => page = Some(PathBuf::from(value)),
            Some("--browser") => browser = Some(PathBuf::from(value)),
            Some("--width") => width = value.to_str().ok_or("invalid width")?.parse()?,
            Some("--height") => height = value.to_str().ok_or("invalid height")?.parse()?,
            _ => return Err(format!("unknown option: {}", flag.to_string_lossy()).into()),
        }
    }
    let page =
        page.ok_or("usage: pg-page-check --page FILE [--browser PATH] [--width N --height N]")?;
    if width == 0 || height == 0 {
        return Err("viewport dimensions must be positive".into());
    }
    Ok(pg_page_check::check(
        &page,
        &pg_page_check::browser(browser)?,
        width,
        height,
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
