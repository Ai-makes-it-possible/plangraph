//! Publish a generation to the snapshot file and its signature.
use super::{
    bridge::{Exception, SnapshotResult},
    cache::{bytes, Generation, Head},
    timing::measured,
    Object, Python, Result as BridgeResult,
};
use std::{
    io::{BufRead, BufReader},
    path::Path,
};

/// Recognize an intact cached pair without loading a second snapshot body into memory.
fn same_file(path: &Path, mut expected: &[u8]) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut reader = BufReader::new(file);
    loop {
        let Ok(chunk) = reader.fill_buf() else {
            return false;
        };
        if chunk.is_empty() {
            return expected.is_empty();
        }
        if !expected.starts_with(chunk) {
            return false;
        }
        let count = chunk.len();
        expected = &expected[count..];
        reader.consume(count);
    }
}

/// Publish prepared bytes with the existing signature-first ordering and ticket lock.
pub(super) fn publish<'py>(
    py: &'py Python,
    server: &Object<'py>,
    publication: &Object<'py>,
    ticket: &Object<'py>,
    generation: &Generation,
) -> SnapshotResult<'py, usize> {
    let path = py
        .module("pathlib")?
        .method("Path", &[&server.attr("config")?.attr("snapshot")?])?;
    let sign = py.module("plangraph.keeper.snapshot_sign")?;
    let sig_path = sign.method("sig_path", &[&path])?;
    let pathname = |path: &Object<'_>| -> BridgeResult<String> {
        py.decode(&py.module("os")?.method("fspath", &[path])?)
    };
    let body_name = pathname(&path)?;
    let sig_name = pathname(&sig_path)?;
    py.with(&publication.attr("lock")?, |_| {
        Ok((|| -> SnapshotResult<'py, usize> {
            let previous: Option<Head> = publication
                .attr_or_none("_native_snapshot_head")?
                .decode_json()?;
            // At one event number the deployment rows can still differ; the ticket orders those.
            let older =
                ticket.decode_json::<i64>()? <= publication.attr("latest")?.decode_json::<i64>()?;
            if previous.as_ref().is_some_and(|head| {
                head.0 > generation.head.0 || head.0 == generation.head.0 && older
            }) {
                return Ok(0);
            }
            let intact = previous.as_ref() == Some(&generation.head)
                && py.native(|| {
                    same_file(Path::new(&body_name), &generation.file)
                        && generation
                            .signature
                            .as_ref()
                            .is_none_or(|sig| same_file(Path::new(&sig_name), sig))
                });
            if intact {
                publication.set("latest", ticket)?;
                return Ok(0);
            }
            let yes = py.module("builtins")?.attr("True")?;
            Exception::call(
                &path.attr("parent")?.attr("mkdir")?,
                &[],
                &[("parents", &yes), ("exist_ok", &yes)],
            )?;
            let writer = measured(
                &py.module("plangraph.keeper.snapshot_io")?
                    .attr("_atomic_write")?,
                "write_ms",
            )?;
            if let Some(signature) = &generation.signature {
                Exception::call(&writer, &[&sig_path, &bytes(py, signature)?], &[])?;
            }
            Exception::call(&writer, &[&path, &bytes(py, &generation.file)?], &[])?;
            publication.set("_native_snapshot_head", &py.json(&generation.head)?)?;
            publication.set("latest", ticket)?;
            Ok(generation.file.len())
        })())
    })?
}
