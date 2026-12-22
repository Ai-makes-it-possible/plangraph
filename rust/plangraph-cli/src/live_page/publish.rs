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
    let served = cfg.out.join("plan-cdn.html");
    crate::atomic::regular(&served)?;
    let rewrite = local && rewritable(&html);
    if rewrite {
        install_libraries(cfg, &mut html)?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(served)?.write_all(html.as_bytes())?;
    Ok((local && !rewrite).then_some(UNCHANGED))
}

pub(super) const UNCHANGED: &str =
    "pinned CDN script tags did not each occur once; published the page unchanged";

/// Local scripts need each pinned CDN tag exactly once.
pub(super) fn rewritable(html: &str) -> bool {
    GRAPH_LIBRARIES
        .iter()
        .all(|library| html.matches(&library.cdn_tag()).count() == 1)
}

/// Read both libraries with their licences and point the page's script tags at `lib/`.
pub(super) fn libraries(
    cfg: &Config,
    html: &mut String,
) -> io::Result<Vec<(&'static str, Vec<u8>, fs::Permissions)>> {
    let source = cfg.export();
    let mut files = Vec::new();
    for library in GRAPH_LIBRARIES {
        for (relative, name) in library.files() {
            let original = source.join(relative);
            let metadata = fs::symlink_metadata(&original)?;
            if !metadata.is_file() {
                return Err(io::Error::other(
                    "exported library or licence is not a regular file",
                ));
            }
            let bytes = fs::read(original)?;
            if name == library.file {
                let digest = format!("{:x}", Sha256::digest(&bytes));
                let tag = library.cdn_tag();
                let local = tag.replace(library.url, &format!("lib/{name}?v={}", &digest[..12]));
                *html = html.replacen(&tag, &local, 1);
            }
            files.push((name, bytes, metadata.permissions()));
        }
    }
    Ok(files)
}

/// Stage the complete local library set before replacing any served asset.
fn install_libraries(cfg: &Config, html: &mut String) -> io::Result<()> {
    let lib = cfg.out.join("lib");
    match fs::symlink_metadata(&lib) {
        Ok(metadata) if metadata.is_dir() => (),
        Ok(_) => return Err(io::Error::other("lib must be a regular directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(&lib)?,
        Err(error) => return Err(error),
    }
    let mut staged = Vec::new();
    for (name, bytes, permissions) in libraries(cfg, html)? {
        let mut file = tempfile::NamedTempFile::new_in(&lib)?;
        file.write_all(&bytes)?;
        file.as_file().set_permissions(permissions)?;
        staged.push((file, lib.join(name)));
    }
    for (file, destination) in staged {
        file.persist(destination).map_err(|error| error.error)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "publish_tests.rs"]
mod tests;
