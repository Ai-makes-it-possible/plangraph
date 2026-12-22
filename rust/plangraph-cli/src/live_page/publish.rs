//! Publish served graph assets and overwrite the mounted HTML inode.

use super::Config;
use pg_page_check::GRAPH_LIBRARIES;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

/// Validate the staged page, install regular assets and then overwrite the served page.
pub(super) fn publish(cfg: &Config, page: &Path, local: bool) -> io::Result<Option<&'static str>> {
    let mut html = fs::read_to_string(page)?;
    if !html.contains("</html>") {
        return Err(io::Error::other("rendered page is empty or incomplete"));
    }
    let _lock = crate::atomic::lock(&cfg.state)?;
    let source = cfg.export().join("vendor");
    let lib = cfg.out.join("lib");
    match fs::symlink_metadata(&lib) {
        Ok(metadata) if metadata.is_dir() => (),
        Ok(_) => return Err(io::Error::other("lib must be a regular directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(&lib)?,
        Err(error) => return Err(error),
    }
    let rewrite = local
        && GRAPH_LIBRARIES
            .iter()
            .all(|library| html.matches(library.url).count() == 1);
    let mut staged = Vec::new();
    for library in GRAPH_LIBRARIES {
        for name in [library.file, library.licence] {
            let original = source.join(name);
            let metadata = fs::symlink_metadata(&original)?;
            if !metadata.is_file() {
                return Err(io::Error::other(
                    "exported library or licence is not a regular file",
                ));
            }
            let bytes = fs::read(original)?;
            if rewrite && name == library.file {
                let digest = format!("{:x}", Sha256::digest(&bytes));
                html = html.replacen(library.url, &format!("lib/{name}?v={}", &digest[..12]), 1);
            }
            let mut file = tempfile::NamedTempFile::new_in(&lib)?;
            file.write_all(&bytes)?;
            file.as_file().set_permissions(metadata.permissions())?;
            staged.push((file, lib.join(name)));
        }
    }
    let served = cfg.out.join("plan-cdn.html");
    crate::atomic::regular(&served)?;
    for (file, destination) in staged {
        file.persist(destination).map_err(|error| error.error)?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(served)?.write_all(html.as_bytes())?;
    Ok((local && !rewrite)
        .then_some("pinned CDN URLs did not each occur once; published the page unchanged"))
}

#[cfg(test)]
#[path = "publish_tests.rs"]
mod tests;
