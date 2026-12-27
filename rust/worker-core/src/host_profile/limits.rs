use serde::Deserialize;

/// Optional site limits layered over the fleet's workload defaults.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementLimits {
    pub max_load_per_core: Option<f64>,
    pub max_writers: Option<u32>,
    pub min_free_gb: Option<u64>,
}

impl PlacementLimits {
    /// Check the same CPU limit and disk floor ranges as registry caps.
    pub(super) fn validate(&self) -> Result<(), String> {
        if !crate::hosts::valid_placement_limits(self.max_load_per_core, self.min_free_gb) {
            return Err("host profile: invalid placement load limit or disk floor".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::HostProfile;

    /// The schema example gives operators one writer cap to edit.
    #[test]
    fn example_profile_has_one_writer_cap() {
        let text = include_str!("../../../../configuration/hosts/example-host.toml");
        let profile = HostProfile::parse(text).unwrap();
        assert_eq!(profile.writer_limit(), Some(4));
        assert_eq!(profile.max_writers, Some(4));
        assert_eq!(profile.limits.max_writers, None);
    }

    /// Per-host placement settings are typed and retain the existing writer cap precedence.
    #[test]
    fn profile_placement_limits_are_validated() {
        let profile = HostProfile::parse(
            "host = 'fixture'\nmax_writers = 8\n[limits]\nmax_writers = 3\nmax_load_per_core = 0.7\nmin_free_gb = 35\n",
        ).unwrap();
        assert_eq!(profile.writer_limit(), Some(3));
        assert_eq!(profile.limits.max_load_per_core, Some(0.7));
        assert_eq!(profile.limits.min_free_gb, Some(35));
        for text in [
            "max_load_per_core = 0",
            "max_load_per_core = nan",
            "min_free_gb = -1",
            "unknown = 1",
        ] {
            assert!(HostProfile::parse(&format!("host = 'fixture'\n[limits]\n{text}\n")).is_err());
        }
    }
}
