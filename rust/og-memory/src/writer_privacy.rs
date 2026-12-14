//! Check graph records against the operator-provisioned list of private identifiers.
use crate::{io::Error, text_fields, Envelope, Refusal};
use std::{fs::File, io::Read, path::Path};

pub(super) struct WriterPrivacy(Vec<String>);

impl WriterPrivacy {
    /// Load a bounded list of case-insensitive private identifiers.
    pub(super) fn load(path: &Path) -> Result<Self, Error> {
        let mut text = String::new();
        File::open(path)
            .and_then(|file| file.take(65_537).read_to_string(&mut text))
            .map_err(|_| Error::Outage)?;
        let terms: Vec<_> = text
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
