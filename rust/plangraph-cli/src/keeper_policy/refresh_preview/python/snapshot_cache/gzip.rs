//! Negotiate and encode the compressed representation of a canonical snapshot.
use flate2::{write::GzEncoder, Compression};
use std::io::Write;

use super::{Object, Result};

/// Check preferences after authorization, including multiple field lines.
pub(super) fn requested(handler: &Object<'_>) -> Result<bool> {
    let py = handler.python;
    let empty = py.module("builtins")?.method("list", &[])?;
    let fields: Vec<String> = handler
        .attr("headers")?
        .method("get_all", &[&py.text("Accept-Encoding")?, &empty])?
        .decode_json()?;
    Ok(allowed(&fields))
}

/// An explicit gzip refusal takes precedence over a wildcard.
fn allowed(fields: &[String]) -> bool {
    let mut gzip = None;
    let mut wildcard = false;
    for field in fields.iter().flat_map(|line| line.split(',')) {
        let (coding, quality) = field.split_once(';').unwrap_or((field, "q=1"));
        let positive = positive_quality(quality);
        let coding = coding.trim();
        if coding.eq_ignore_ascii_case("gzip") {
            gzip = Some(gzip.unwrap_or(true) && positive);
        } else if coding == "*" {
            wildcard |= positive;
        }
    }
    gzip.unwrap_or(wildcard)
}

/// Validate the HTTP qvalue grammar and require a value greater than zero.
fn positive_quality(parameter: &str) -> bool {
    let Some((name, value)) = parameter.split_once('=') else {
        return false;
    };
    if !name.trim().eq_ignore_ascii_case("q") {
        return false;
    }
    let value = value.trim();
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if fraction.len() > 3 || !fraction.bytes().all(|digit| digit.is_ascii_digit()) {
        return false;
    }
    match whole {
        "0" => fraction.bytes().any(|digit| digit != b'0'),
        "1" => fraction.bytes().all(|digit| digit == b'0'),
        _ => false,
    }
}

/// Use level 1 to keep the one-time compression cost low on the request path.
pub(super) fn encode(body: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(body).map_err(|error| error.to_string())?;
    encoder.finish().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Match coding tokens exactly and honor explicit refusal over wildcard allowance.
    #[test]
    fn snapshot_gzip_quality_is_negotiated() {
        for (fields, expected) in [
            (&[][..], false),
            (&[""][..], false),
            (&["br, GZip; Q=0.001"][..], true),
            (&["x-gzip, br"][..], false),
            (&["gzip;q=0.000"][..], false),
            (&["*;q=1", "gzip;q=0"][..], false),
            (&["gzip;q=1.001"][..], false),
            (&["br, *;q=0.1"][..], true),
            (&["gzip", "*;q=0"][..], true),
        ] {
            let fields: Vec<_> = fields.iter().map(|field| (*field).to_owned()).collect();
            assert_eq!(allowed(&fields), expected, "{fields:?}");
        }
    }
}
