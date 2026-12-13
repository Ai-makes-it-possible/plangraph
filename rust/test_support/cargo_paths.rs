/// Resolve a Cargo path in the active checkout, including nextest's relocated binary paths.
macro_rules! cargo_path {
    ($name:literal) => {{
        $name
            .strip_prefix("CARGO_BIN_EXE_")
            .and_then(|name| std::env::var_os(format!("NEXTEST_BIN_EXE_{name}")))
            .or_else(|| std::env::var_os($name))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(env!($name)))
    }};
}

pub(crate) use cargo_path;
