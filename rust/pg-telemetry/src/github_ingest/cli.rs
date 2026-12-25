//! The ingestion commands. Writing needs its own DSN file; the reader's role cannot write.
use std::{env, fs};

use chrono::{DateTime, Days, NaiveDate, Utc};
use postgres::{Client, NoTls};

use super::{daily, persist, schema_sql, stamp, GhSource};

pub const COMMANDS: [&str; 4] = ["ingest-schema", "ingest", "daily", "parts"];

const USAGE: &str = "usage: pg-telemetry ingest-schema | ingest --repo OWNER/NAME [--since RFC3339] \
| daily --repo OWNER/NAME [--day YYYY-MM-DD] | parts --repo OWNER/NAME --batch-pr N --manifest FILE";

#[derive(Debug, PartialEq)]
pub enum Command {
    Schema,
    Ingest {
        repo: String,
        since: Option<String>,
    },
    Daily {
        repo: String,
        day: Option<NaiveDate>,
    },
    Parts {
        repo: String,
        batch_pr: i64,
        manifest: String,
    },
}

/// `owner/name` as GitHub spells them; anything that could change the request path is refused.
fn repository(value: &str) -> Result<String, String> {
    let part = |text: &str| {
        !text.is_empty()
            && !text.starts_with('.')
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    match value.split_once('/') {
        Some((owner, name)) if part(owner) && part(name) => Ok(value.to_string()),
        _ => Err("--repo must be OWNER/NAME".into()),
    }
}

pub fn parse(arguments: &[String]) -> Result<Command, String> {
    let (name, rest) = arguments.split_first().ok_or(USAGE)?;
    if rest.len() % 2 != 0 {
        return Err(USAGE.into());
    }
    let mut options: Vec<(&str, &str)> = rest
        .chunks(2)
        .map(|pair| (pair[0].as_str(), pair[1].as_str()))
        .collect();
    let mut take = |option: &str| {
        let at = options.iter().position(|(name, _)| *name == option)?;
        Some(options.remove(at).1)
    };
    let command = match name.as_str() {
        "ingest-schema" => Command::Schema,
        "ingest" => Command::Ingest {
            repo: repository(take("--repo").ok_or(USAGE)?)?,
            since: take("--since")
                .map(|value| {
                    DateTime::parse_from_rfc3339(value)
                        .map(|time| stamp(time.with_timezone(&Utc)))
                        .map_err(|_| "invalid --since timestamp")
                })
                .transpose()?,
        },
        "daily" => Command::Daily {
            repo: repository(take("--repo").ok_or(USAGE)?)?,
            day: take("--day")
                .map(|value| value.parse().map_err(|_| "invalid --day date"))
                .transpose()?,
        },
        "parts" => Command::Parts {
            repo: repository(take("--repo").ok_or(USAGE)?)?,
            batch_pr: take("--batch-pr")
                .and_then(|value| value.parse().ok())
                .ok_or(USAGE)?,
            manifest: take("--manifest").ok_or(USAGE)?.to_string(),
        },
        _ => return Err(USAGE.into()),
    };
    if !options.is_empty() {
        return Err(USAGE.into());
    }
    Ok(command)
}

/// The writer connection, refused before anything is read from GitHub.
fn writer() -> Result<Client, String> {
    let path = env::var_os("PG_TELEMETRY_WRITER_DSN_FILE")
        .ok_or("PG_TELEMETRY_WRITER_DSN_FILE is required")?;
    let dsn = fs::read_to_string(path).map_err(|_| "cannot read the telemetry writer DSN file")?;
    Client::connect(dsn.trim(), NoTls).map_err(|_| "cannot connect to telemetry PostgreSQL".into())
}

pub fn run(arguments: &[String]) -> Result<(), String> {
    let command = parse(arguments)?;
    let schema = env::var("PG_TELEMETRY_SCHEMA").unwrap_or_else(|_| "telemetry".into());
    let schema = crate::quote_schema(&schema).map_err(|_| "invalid telemetry schema name")?;
    let now = Utc::now();
    match command {
        Command::Schema => println!("{}", schema_sql(&schema)),
        Command::Ingest { repo, since } => {
            let mut client = writer()?;
            let mut source = GhSource { repo: repo.clone() };
            let summary = persist::ingest(
                &mut source,
                &mut client,
                &schema,
                &repo,
                now,
                since.as_deref(),
            )?;
            println!(
                "{}",
                serde_json::json!({"rows": summary.rows, "gaps": summary.gaps})
            );
            if !summary.gaps.is_empty() {
                return Err(format!("{} parts could not be read", summary.gaps.len()));
            }
        }
        Command::Daily { repo, day } => {
            let today = now.date_naive();
            let day = day.unwrap_or(today - Days::new(1));
            daily::daily(&mut writer()?, &schema, &repo, day, today)?;
        }
        Command::Parts {
            repo,
            batch_pr,
            manifest,
        } => {
            let text =
                fs::read_to_string(manifest).map_err(|_| "cannot read the train manifest")?;
            let parts = daily::manifest_parts(&text)?;
            let rows = daily::record_parts(&mut writer()?, &schema, &repo, batch_pr, &parts)?;
            println!("{}", serde_json::json!({"rows": rows}));
        }
    }
    Ok(())
}
