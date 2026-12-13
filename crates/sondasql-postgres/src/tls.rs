//! TLS for PostgreSQL through rustls, like the other drivers: the
//! certificate is checked against the web roots (and the session's own
//! authority), against another name when the connection goes through an
//! SSH tunnel, only for its authority, or not at all. A session can show
//! a certificate of its own.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use sondasql_core::{Error, TlsFiles, TlsMode};
use tokio_postgres_rustls::MakeRustlsConnect;

#[derive(Debug)]
struct Verifier {
    inner: Arc<WebPkiServerVerifier>,
    /// Accept any certificate.
    any: bool,
    /// Accept a certificate of a trusted authority for any name.
    any_name: bool,
    /// The name the certificate must be valid for instead of the host.
    name: Option<ServerName<'static>>,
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
        if self.any {
            return Ok(ServerCertVerified::assertion());
        }
        let name = self.name.as_ref().unwrap_or(server_name);
        match self
            .inner
            .verify_server_cert(end_entity, intermediates, name, ocsp_response, now)
        {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) if self.any_name => Ok(ServerCertVerified::assertion()),
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// The TLS connector of `mode`; `tls_host` replaces the host the
/// certificate is checked for.
pub(crate) fn connector(
    mode: TlsMode,
    tls_host: Option<&str>,
    files: &TlsFiles,
) -> Result<MakeRustlsConnect, Error> {
    // rustls deprecates the ring provider since 0.23.48, which has no
    // post-quantum key exchange. The whole TLS stack of the app (MySQL,
    // the update check) is built on ring, so this stays with it too.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let file_error = |path: &str, e: &dyn std::fmt::Display| Error::Tls(format!("{path}: {e}"));
    if !files.ca.is_empty() {
        for cert in
            CertificateDer::pem_file_iter(&files.ca).map_err(|e| file_error(&files.ca, &e))?
        {
            let cert = cert.map_err(|e| file_error(&files.ca, &e))?;
            roots.add(cert).map_err(|e| file_error(&files.ca, &e))?;
        }
    }
    let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .map_err(|e| Error::Tls(e.to_string()))?;
    let name = tls_host
        .map(|host| ServerName::try_from(host.to_owned()))
        .transpose()
        .map_err(|e| Error::Tls(e.to_string()))?;
    let verifier = Verifier {
        inner,
        any: mode == TlsMode::Unverified,
        any_name: mode == TlsMode::VerifiedCa,
        name,
    };
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Tls(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier));
    let config = if files.cert.is_empty() || files.key.is_empty() {
        builder.with_no_client_auth()
    } else {
        let chain = CertificateDer::pem_file_iter(&files.cert)
            .map_err(|e| file_error(&files.cert, &e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| file_error(&files.cert, &e))?;
        let key =
            PrivateKeyDer::from_pem_file(&files.key).map_err(|e| file_error(&files.key, &e))?;
        builder
            .with_client_auth_cert(chain, key)
            .map_err(|e| Error::Tls(e.to_string()))?
    };
    Ok(MakeRustlsConnect::new(config))
}
