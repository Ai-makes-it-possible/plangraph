//! The installed `fleet-msg`: it starts the checkout's client from any folder.

fn main() {
    let args = std::env::args_os().skip(1).collect();
    std::process::exit(plangraph_cli::fleet_client::run(args));
}
