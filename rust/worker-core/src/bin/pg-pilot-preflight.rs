//! Linux pilot preparation and verification with value-free diagnostics.

#[cfg(target_os = "linux")]
#[path = "pilot_preflight/cli.rs"]
mod cli;

/// Run one pilot operation and preserve its exit status.
fn main() -> std::process::ExitCode {
    #[cfg(target_os = "linux")]
    let code = cli::run();
    #[cfg(not(target_os = "linux"))]
    let code = {
        println!("REFUSE platform pilot preflight requires Linux");
        2
    };
    std::process::ExitCode::from(code)
}
