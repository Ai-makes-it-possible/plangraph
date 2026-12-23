//! The installed checker of a session's handoff card; see `plangraph_cli::handoff_check`.

fn main() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().unwrap_or_default())
        .collect();
    std::process::exit(plangraph_cli::handoff_check::run(&args));
}
