//! Read a spec set once, then use its validated packet in each brief.

use super::{full_sha, key_parts, packet, safe_stem, start};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Render all roles after validating the bytes they share.
pub(super) fn render(key: &str, args: &[String]) -> Result<Value, String> {
    let (project, id) = if key.contains(':') {
        let (project, id) = key_parts(key)?;
        (Some(project), id)
    } else if safe_stem(key) {
        (None, key)
    } else {
        return Err("item key cannot name a spec set".into());
    };
    let run = RunValues::parse(args)?;
    let root = Path::new("docs/specs")
        .canonicalize()
        .map_err(|e| format!("docs/specs: {e}"))?;
    let checkout = std::env::current_dir()
        .and_then(|path| path.canonicalize())
        .map_err(|e| format!("spec checkout: {e}"))?;
    if !root.starts_with(checkout) {
        return Err("spec directory leaves the current repository".into());
    }
    let spec_path = root.join(format!("{id}.md"));
    let spec = read(&root, &spec_path)?;
    let tree = read(&root, &root.join(format!("{id}.tree.tsv")))?;
    let card = read(&root, &root.join(format!("{id}.card.yaml")))?;
    let verified = packet::validate(id, project, &spec, &tree, &card, run.strict)?;
    let suffix = run.suffix(verified.base)?;
    let digests = verified.digests;
    let design = verified.design;
    let packet = format!(
        "## Item packet {id}\n\nSpec SHA-256 {}\n\n{}\n\n### Tree\n\n{}\n### Card\n\n{}\n",
        digests["spec"].as_str().unwrap(),
        design.trim_end(),
        fenced("tsv", &tree),
        fenced("yaml", &card),
    );
    Ok(json!({
        "key": key, "digests": digests, "item_packet": packet,
        "writer": format!("# Writer brief\n\n{packet}{suffix}"),
        "review": format!("# Review brief\n\n{packet}{suffix}"),
        "fix_round": format!("# Fix-round brief\n\n{packet}{suffix}"),
    }))
}

/// Require one file within the spec directory, including after symlink resolution.
fn read(root: &Path, path: &Path) -> Result<String, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let canonical = path.canonicalize().map_err(|e| format!("{name}: {e}"))?;
    if !canonical.starts_with(root) || !canonical.is_file() {
        return Err(format!("{name}: expected a file within docs/specs"));
    }
    std::fs::read_to_string(canonical).map_err(|e| format!("{name}: {e}"))
}

/// Preserve raw tree and card bytes in a Markdown fence that cannot close mid-file.
fn fenced(language: &str, input: &str) -> String {
    let count = 3 + input
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(count);
    let newline = if input.ends_with('\n') { "" } else { "\n" };
    format!("{fence}{language}\n{input}{newline}{fence}\n")
}

#[derive(Default)]
struct RunValues {
    strict: bool,
    head: Option<String>,
    round: Option<u32>,
    findings: Option<PathBuf>,
}

impl RunValues {
    /// Parse optional run metadata without letting it affect the item packet.
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            if flag == "--strict" {
                if std::mem::replace(&mut options.strict, true) {
                    return Err("duplicate spec render option --strict".into());
                }
                continue;
            }
            let value = args.next().ok_or("spec render option requires a value")?;
            match flag.as_str() {
                "--head" if options.head.is_none() && full_sha(value) => {
                    options.head = Some(value.clone())
                }
                "--round" if options.round.is_none() => {
                    options.round = Some(
                        value
                            .parse::<std::num::NonZeroU32>()
                            .map_err(|_| "--round requires a positive integer")?
                            .get(),
                    );
                }
                "--findings" if options.findings.is_none() => options.findings = Some(value.into()),
                flag => return Err(format!("invalid or duplicate spec render option {flag}")),
            }
        }
        Ok(options)
    }

    /// Render the run metadata after the packet in every brief.
    fn suffix(&self, base: &str) -> Result<String, String> {
        let findings = self
            .findings
            .as_ref()
            .map(std::fs::read_to_string)
            .transpose()
            .map_err(|e| format!("read findings: {e}"))?;
        let head = match &self.head {
            Some(head) => head.clone(),
            None => start::base_commit()?,
        };
        Ok(format!(
            "## Run values\n\nBASE: {base}\nHEAD: {}\nROUND: {}\n\n## Findings\n\n{}\n",
            head,
            self.round.unwrap_or(1),
            findings.as_deref().unwrap_or("").trim_end()
        ))
    }
}
