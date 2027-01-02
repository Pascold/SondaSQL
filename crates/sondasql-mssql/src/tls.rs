//! TLS for SQL Server through rustls, like the other drivers: the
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

#[derive(Debug)]
struct Verifier {
    inner: Arc<WebPkiServerVerifier>,
    /// Accept any certificate, and its signature unread: the certificate
    /// SQL Server makes for itself is of version 1, which webpki does not
    /// parse, and proves nothing either way.
    any: bool,
    /// Accept a certificate of a trusted authority for any name.
    any_name: bool,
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
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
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
        if self.any {
            return Ok(HandshakeSignatureValid::assertion());
        }
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        if self.any {
            return Ok(HandshakeSignatureValid::assertion());
        }
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// The TLS client of `mode`. In strict mode TLS comes before everything
/// else and the protocol is announced; otherwise the handshake travels in
/// packets of TDS 7, which knows no TLS 1.3.
pub(crate) fn config(mode: TlsMode, files: &TlsFiles) -> Result<Arc<ClientConfig>, Error> {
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
    let verifier = Verifier {
        inner,
        // The certificate of an unencrypted session only hides the
        // password from who listens.
        any: matches!(mode, TlsMode::Unverified | TlsMode::Disabled),
        any_name: mode == TlsMode::VerifiedCa,
    };
    let strict = mode == TlsMode::Strict;
    let versions: &[&rustls::SupportedProtocolVersion] = if strict {
        &[&rustls::version::TLS13, &rustls::version::TLS12]
    } else {
        &[&rustls::version::TLS12]
    };
    let builder = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .map_err(|e| Error::Tls(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier));
    let mut config = if files.cert.is_empty() || files.key.is_empty() {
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
    if strict {
        config.alpn_protocols = vec![b"tds/8.0".to_vec()];
    }
    Ok(Arc::new(config))
}

/// The name the certificate is checked for.
pub(crate) fn server_name(host: &str) -> Result<ServerName<'static>, Error> {
    ServerName::try_from(host.to_owned()).map_err(|e| Error::Tls(e.to_string()))
}

/// A failed handshake, with what to change when the certificate is to
/// blame.
pub(crate) fn handshake_error(error: &std::io::Error, mode: TlsMode) -> Error {
    let certificate = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .is_some_and(|e| matches!(e, rustls::Error::InvalidCertificate(_)));
    if !certificate {
        return Error::Tls(error.to_string());
    }
    // The certificate SQL Server makes for itself is of an old version that
    // no check accepts.
    if error.to_string().contains("UnsupportedCertVersion") {
        return Error::Tls(
            "the server made its certificate itself, so nothing proves that it is the right server: turn on “Trust the server certificate” if you know it, or give the server a certificate of its own"
                .into(),
        );
    }
    Error::Tls(if mode == TlsMode::Strict {
        format!(
            "the certificate of the server is not trusted ({error}): choose the file of the authority that signed it, or connect to the host name it was made for"
        )
    } else {
        format!(
            "the certificate of the server is not trusted ({error}): choose the file of the authority that signed it, connect to the host name it was made for, or turn on “Trust the server certificate” if you know this server"
        )
    })
}
