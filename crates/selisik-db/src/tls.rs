//! Encrypted connections, with the same rules for every database.

use crate::{Error, Result};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, ring, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use selisik_core::connection::{ConnectionKind, SavedConnection};
use std::sync::Arc;

/// Many servers have a certificate they signed themselves. The certificate is
/// only checked if the connection names a file, so that TLS works without one.
/// Redis is hosted more often than not, so there it is always checked.
pub(crate) fn checks_certificate(connection: &SavedConnection) -> bool {
    let files = [
        &connection.ssl_ca_file,
        &connection.ssl_cert_file,
        &connection.ssl_key_file,
    ];
    let named = files.into_iter().any(|file| filled(file).is_some());
    connection.ssl_reject_unauthorized && (named || connection.kind == ConnectionKind::Redis)
}

pub(crate) fn filled(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|text| !text.is_empty())
}

/// `ring` builds everywhere without other tools. It is deprecated because it
/// lacks post-quantum key exchange, which few database servers offer yet.
#[allow(deprecated)]
fn provider() -> CryptoProvider {
    ring::default_provider()
}

pub(crate) fn config(connection: &SavedConnection) -> Result<ClientConfig> {
    let provider = Arc::new(provider());
    let verifier = Verifier::new(connection, provider.clone())?;
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(Error::connect)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier));
    let files = (
        filled(&connection.ssl_cert_file),
        filled(&connection.ssl_key_file),
    );
    let (Some(cert), Some(key)) = files else {
        return Ok(builder.with_no_client_auth());
    };
    let chain = certificates(cert)?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|error| unreadable(key, error))?;
    builder
        .with_client_auth_cert(chain, key)
        .map_err(Error::connect)
}

fn unreadable(path: &str, error: impl std::fmt::Display) -> Error {
    Error::Connect(format!("{path}: {error}"))
}

fn certificates(path: &str) -> Result<Vec<CertificateDer<'static>>> {
    CertificateDer::pem_file_iter(path)
        .and_then(Iterator::collect)
        .map_err(|error| unreadable(path, error))
}

#[derive(Debug)]
struct Verifier {
    provider: Arc<CryptoProvider>,
    /// `None` accepts any certificate.
    checked: Option<Arc<WebPkiServerVerifier>>,
    /// Certificates from the user's own file.
    trusted: Vec<CertificateDer<'static>>,
}

impl Verifier {
    fn new(connection: &SavedConnection, provider: Arc<CryptoProvider>) -> Result<Self> {
        let trusted = filled(&connection.ssl_ca_file)
            .map(certificates)
            .transpose()?;
        let trusted = trusted.unwrap_or_default();
        let mut checked = None;
        if checks_certificate(connection) {
            let mut roots = RootCertStore::empty();
            if trusted.is_empty() {
                roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            } else {
                roots.add_parsable_certificates(trusted.iter().cloned());
            }
            let builder =
                WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone());
            checked = Some(builder.build().map_err(Error::connect)?);
        }
        Ok(Self {
            provider,
            checked,
            trusted,
        })
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match &self.checked {
            // The user's file has this very certificate, which signed itself.
            Some(_) if self.trusted.contains(end_entity) => Ok(ServerCertVerified::assertion()),
            Some(checked) => checked.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            ),
            None => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, signature, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, signature, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
