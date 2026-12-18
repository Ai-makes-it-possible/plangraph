//! Check graph records against the operator-provisioned list of private identifiers.
use crate::{credentials::open_private_file, io::Error, text_fields, Envelope, Refusal};
use std::{io::Read, path::Path};

pub(super) struct WriterPrivacy(Vec<String>);

impl WriterPrivacy {
    /// Load a bounded list of case-insensitive identifiers from a private regular file.
    pub(super) fn load(path: &Path) -> Result<Self, Error> {
        let mut text = String::new();
        open_private_file(path)?
            .take(65_537)
            .read_to_string(&mut text)
            .map_err(|_| Error::Outage)?;
        let terms: Vec<_> = text
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_lowercase)
            .collect();
        if terms.is_empty() || text.len() > 65_536 {
            return Err(Error::Outage);
        }
        Ok(Self(terms))
    }

    /// Refuse foreign projects and private identifiers without echoing their values.
    pub(super) fn guard(&self, envelope: &Envelope) -> Result<(), Error> {
        if !matches!(envelope.project.as_str(), "global" | "plangraph") {
            return Err(Error::InvalidScope);
        }
        for field in text_fields(envelope) {
            let field = field.to_lowercase();
            if self.0.iter().any(|term| field.contains(term)) {
                return Err(Error::Refused(Refusal::Private));
            }
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use pg_worker_core::executable_test_support::write_private_executable;
    use std::{
        fs::{self, Permissions},
        os::unix::fs::PermissionsExt,
    };

    /// Refuse identifiers from shared files and accept owner-only regular files.
    #[test]
    fn writer_terms_require_private_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("terms");
        write_private_executable(&path, "fictional-workspace\n");
        assert_eq!(
            WriterPrivacy::load(&path).err(),
            Some(Error::Outage),
            "mode 700"
        );
        for permissions in [
            Permissions::from_mode(0o640),
            Permissions::from_mode(0o604),
            Permissions::from_mode(0o660),
        ] {
            let mode = permissions.mode();
            fs::set_permissions(&path, permissions).unwrap();
            assert_eq!(
                WriterPrivacy::load(&path).err(),
                Some(Error::Outage),
                "mode {mode:o}"
            );
        }
        for permissions in [Permissions::from_mode(0o600), Permissions::from_mode(0o400)] {
            let mode = permissions.mode();
            fs::set_permissions(&path, permissions).unwrap();
            assert!(WriterPrivacy::load(&path).is_ok(), "mode {mode:o}");
        }
        assert_eq!(WriterPrivacy::load(dir.path()).err(), Some(Error::Outage));
    }

    /// The first identifier is enforced even when the file starts with a UTF-8 BOM.
    #[test]
    fn writer_terms_match_bom_prefixed_first_line() {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(
            file.path(),
            "\u{feff}  Fictional-Workspace\r\n# comment\r\n",
        )
        .unwrap();
        let privacy = WriterPrivacy::load(file.path()).unwrap();
        let mut fact = crate::tests::fact();
        fact.source.path = "docs/fictional-workspace/notes.md".into();
        assert_eq!(privacy.guard(&fact), Err(Error::Refused(Refusal::Private)));
    }

    /// A BOM and comments alone do not establish a writer privacy policy.
    #[test]
    fn writer_terms_reject_bom_without_identifiers() {
        let file = tempfile::NamedTempFile::new().unwrap();
        for contents in ["\u{feff}", "\u{feff}# comment\r\n\r\n"] {
            fs::write(file.path(), contents).unwrap();
            assert_eq!(WriterPrivacy::load(file.path()).err(), Some(Error::Outage));
        }
    }
}
