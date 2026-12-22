//! The native Keeper schema step of the spec claim gate, applied by `plangraph keeper-restart`.
use std::path::Path;

/// The schema version this step records; the revision reader takes it from this line.
pub const NATIVE_VERSION: u32 = 31;

/// The one relation of the gate, addressed by row kind and item key.
const TABLE: &str = "CREATE TABLE IF NOT EXISTS spec_gate_rows (kind TEXT COLLATE \"C\" NOT NULL, key TEXT COLLATE \"C\" NOT NULL, body TEXT NOT NULL, PRIMARY KEY (kind, key))";

/// Create the relation in every Keeper schema, or in `only`, give it to the roles that update
/// items and record the version. Idempotent.
#[cfg(unix)]
pub fn apply(dsn_file: &Path, only: Option<&str>) -> Result<(), String> {
    let contents = std::fs::read_to_string(dsn_file)
        .map_err(|error| format!("read migration DSN file: {error}"))?;
    // The driver's error can quote the connection string.
    let mut client = postgres::Client::connect(dsn(&contents)?, connector()?)
        .map_err(|_| "spec gate migration cannot connect with the migration DSN")?;
    let step = format!(
        r#"DO $step$
DECLARE target text; holder text;
BEGIN
  FOR target IN SELECT a.schemaname FROM pg_tables a JOIN pg_tables b USING (schemaname)
      WHERE a.tablename = 'schema_migrations' AND b.tablename = 'items'
        AND coalesce(current_setting('plangraph.spec_gate_schema', true), '') IN ('', a.schemaname)
        AND pg_has_role(current_user, a.tableowner, 'USAGE')
        AND has_schema_privilege(current_user, a.schemaname, 'CREATE')
  LOOP
    EXECUTE format('SET LOCAL search_path TO %I', target);
    {TABLE};
    FOR holder IN SELECT DISTINCT grantee FROM information_schema.role_table_grants
        WHERE table_schema = target AND table_name = 'items' AND privilege_type = 'UPDATE'
          AND grantee NOT IN (current_user, 'PUBLIC') LOOP
      EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON spec_gate_rows TO %I', holder);
    END LOOP;
    INSERT INTO schema_migrations (version, name, applied_at)
      VALUES ({NATIVE_VERSION}, 'spec claim gate rows',
              to_char(now() AT TIME ZONE 'utc', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'))
      ON CONFLICT (version) DO NOTHING;
  END LOOP;
END
$step$"#
    );
    client
        .execute(
            "SELECT set_config('plangraph.spec_gate_schema', $1, false)",
            &[&only.unwrap_or_default()],
        )
        .map_err(|error| format!("spec gate migration failed: {error}"))?;
    client
        .batch_execute(&step)
        .map_err(|error| format!("spec gate migration failed: {error}"))
}

/// The file holds a DSN or one `PG_DSN=` line, quoted or not, as the admin commands accept it.
#[cfg(unix)]
fn dsn(contents: &str) -> Result<&str, &'static str> {
    const FORM: &str = "migration DSN file: expected a DSN or one PG_DSN= line";
    let trimmed = contents.trim();
    if !trimmed.starts_with("PG_DSN=") {
        return Ok(trimmed);
    }
    let line = contents.strip_suffix('\n').unwrap_or(contents);
    let value = line
        .strip_prefix("PG_DSN=")
        .filter(|value| !value.contains('\n'))
        .ok_or(FORM)?
        .trim();
    match value.chars().next() {
        Some(quote @ ('\'' | '"')) => value
            .strip_prefix(quote)
            .and_then(|value| value.strip_suffix(quote))
            .ok_or(FORM),
        _ => Ok(value),
    }
}

/// libpq's `prefer` and `require`, the modes this driver accepts, encrypt without checking the
/// server certificate; a DSN asking for `verify-ca` or `verify-full` is refused by the driver.
#[cfg(unix)]
fn connector() -> Result<tokio_postgres_rustls::MakeRustlsConnect, String> {
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|error| format!("spec gate migration TLS: {error}"))?
        .dangerous()
        .with_custom_certificate_verifier(std::sync::Arc::new(Libpq(provider)))
        .with_no_client_auth();
    Ok(tokio_postgres_rustls::MakeRustlsConnect::new(config))
}

#[cfg(unix)]
#[derive(Debug)]
struct Libpq(std::sync::Arc<rustls::crypto::CryptoProvider>);

#[cfg(unix)]
impl rustls::client::danger::ServerCertVerifier for Libpq {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, signature, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, signature, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Keeper itself runs on Unix hosts only.
#[cfg(not(unix))]
pub fn apply(_: &Path, _: Option<&str>) -> Result<(), String> {
    Err("the Keeper schema step requires a Unix host".into())
}

#[cfg(all(test, unix))]
#[test]
fn the_dsn_file_is_read_as_the_admin_commands_read_it() {
    let wanted = Ok("postgres://keeper/db?sslmode=require");
    for contents in [
        "postgres://keeper/db?sslmode=require\n",
        "PG_DSN=postgres://keeper/db?sslmode=require",
        "PG_DSN=\"postgres://keeper/db?sslmode=require\"\n",
        "PG_DSN='postgres://keeper/db?sslmode=require'\n",
    ] {
        assert_eq!(dsn(contents), wanted, "{contents}");
    }
    for refused in ["PG_DSN=a\nPG_DSN=b\n", "PG_DSN=\"unclosed\n"] {
        assert!(dsn(refused).is_err(), "{refused}");
    }
}
