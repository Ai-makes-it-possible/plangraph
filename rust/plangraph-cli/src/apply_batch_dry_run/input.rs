use std::path::PathBuf;

const USAGE: &str = "usage: plangraph apply-batch-dry-run BATCH.yaml --token-file PATH [--checkout PATH] [--from N] [--per-op]";

pub(super) struct Options {
    pub batch_file: PathBuf,
    pub token_file: PathBuf,
    checkout: Option<PathBuf>,
    pub from: usize,
    pub per_op: bool,
}

impl Options {
    /// Read the dry-run switches. Outer apply switches are accepted by the compatibility entry point.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut batch_file = None;
        let mut token_file = None;
        let mut checkout = None;
        let mut from = 1;
        let mut per_op = false;
        let mut args = args.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            let (flag, inline) = arg.split_once('=').unwrap_or((arg, ""));
            let mut value = || {
                if inline.is_empty() && flag == arg {
                    args.next().ok_or(USAGE)
                } else {
                    Ok(inline)
                }
            };
            match flag {
                "--token-file" => token_file = Some(PathBuf::from(value()?)),
                "--checkout" => checkout = Some(PathBuf::from(value()?)),
                "--from" => from = value()?.parse().map_err(|_| "--from must be an integer")?,
                "--per-op" => per_op = true,
                "--dry-run" | "--allow-no-whoami" => {}
                "--url" | "--timeout" | "--queue-line" | "--queue-file" => {
                    value()?;
                }
                _ if !arg.starts_with('-') && batch_file.is_none() => {
                    batch_file = Some(PathBuf::from(arg));
                }
                _ => return Err(USAGE.into()),
            }
        }
        Ok(Self {
            batch_file: batch_file.ok_or(USAGE)?,
            token_file: token_file.ok_or(USAGE)?,
            checkout,
            from,
            per_op,
        })
    }

    /// Resolve the source checkout independently of the input batch location.
    pub fn checkout(&self) -> Result<PathBuf, String> {
        let start = match &self.checkout {
            Some(root) => root.clone(),
            None => std::env::current_dir().map_err(|err| err.to_string())?,
        };
        start
            .ancestors()
            .find(|dir| dir.join("src/plangraph/keeper/api.py").is_file())
            .map(PathBuf::from)
            .ok_or_else(|| "Keeper checkout unavailable; pass --checkout PATH".into())
    }
}

pub(super) struct Batch {
    pub ops: Vec<PlanOp>,
}

pub(super) struct PlanOp {
    pub verb: String,
    pub key: String,
    pub replaces_dependencies: bool,
}

impl Batch {
    /// Return the requested slice while preserving file-relative operation indexes.
    pub fn selected(&self, from: usize) -> Result<&[PlanOp], String> {
        if !(1..=self.ops.len()).contains(&from) {
            return Err(format!("--from must be between 1 and {}", self.ops.len()));
        }
        Ok(&self.ops[from - 1..])
    }
}
