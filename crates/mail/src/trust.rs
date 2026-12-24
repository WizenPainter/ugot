//! Which server certificates are accepted.

use crate::{one_line, Certificate, CertificateProblem, Error, Result};
use ugot_core::now_ms;
use rustls_platform_verifier::Verifier;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use tokio_rustls::rustls::{
    self,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{aws_lc_rs, CryptoProvider},
    pki_types::{CertificateDer, ServerName, UnixTime},
    CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme,
};
use x509_parser::prelude::{FromDer, X509Certificate, X509Name};

/// Certificates are checked by the operating system, so company roots and revocations count.
/// A certificate the user chose to trust replaces that check, and then only that one will do.
#[derive(Debug, Clone)]
pub struct Judge { provider: Arc<CryptoProvider>, system: Arc<Verifier>, host: String, trusted: Option<String>, refused: Arc<Mutex<Option<Certificate>>> }

impl Judge {
    pub fn new(host: &str, trusted: Option<&str>) -> Result<Self> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let system = system(&provider)?;
        let trusted = trusted.map(|t| t.chars().filter(char::is_ascii_hexdigit).collect::<String>().to_ascii_lowercase());
        Ok(Self { provider, system, host: host.into(), trusted, refused: Arc::default() })
    }

    pub fn config(&self) -> Result<ClientConfig> {
        let builder = ClientConfig::builder_with_provider(self.provider.clone()).with_safe_default_protocol_versions().map_err(unavailable)?;
        Ok(builder.dangerous().with_custom_certificate_verifier(Arc::new(self.clone())).with_no_client_auth())
    }

    /// Why the last handshake was refused, if the certificate was the reason.
    pub fn objection(&self) -> Option<Error> { self.refused.lock().unwrap_or_else(|e| e.into_inner()).take().map(|c| Error::Certificate(Box::new(c))) }

    /// `None` when trusting this certificate anyway is not a choice to offer.
    fn describe(&self, der: &[u8], sha256: &str, alone: bool, why: Option<&rustls::Error>) -> Option<Certificate> {
        let (_, c) = X509Certificate::from_der(der).ok()?;
        let (from, until) = (c.validity().not_before.timestamp(), c.validity().not_after.timestamp());
        let now = now_ms() / 1000;
        let problem = match why {
            None => CertificateProblem::Changed,
            Some(rustls::Error::InvalidCertificate(CertificateError::Revoked | CertificateError::BadEncoding | CertificateError::BadSignature)) => return None,
            _ if now > until => CertificateProblem::Expired,
            _ if now < from => CertificateProblem::NotYetValid,
            _ if alone && c.subject() == c.issuer() => CertificateProblem::SelfSigned,
            Some(rustls::Error::InvalidCertificate(CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. })) => CertificateProblem::OtherName,
            _ => CertificateProblem::UnknownIssuer,
        };
        Some(Certificate { host: self.host.clone(), problem, issued_to: name(c.subject()), issued_by: name(c.issuer()), expires: Some(until * 1000), sha256: sha256.into() })
    }
}

#[cfg(not(target_os = "linux"))]
fn system(provider: &Arc<CryptoProvider>) -> Result<Arc<Verifier>> { Verifier::new(provider.clone()).map(Arc::new).map_err(unavailable) }
/// On Linux this reads all certificates of the system, which is too much for every connection. New ones count after ten minutes.
#[cfg(target_os = "linux")]
fn system(provider: &Arc<CryptoProvider>) -> Result<Arc<Verifier>> {
    use std::time::{Duration, Instant};
    static LAST: Mutex<Option<(Instant, Arc<Verifier>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, v)) = last.as_ref().filter(|l| l.0.elapsed() < Duration::from_secs(600)) { return Ok(v.clone()) }
    let v = Arc::new(Verifier::new(provider.clone()).map_err(unavailable)?);
    *last = Some((Instant::now(), v.clone()));
    Ok(v)
}

fn unavailable(e: rustls::Error) -> Error { Error::Server(format!("TLS is not available: {e}")) }

/// The common name, or else the organisation.
fn name(n: &X509Name) -> String {
    let first = n.iter_common_name().chain(n.iter_organization()).find_map(|a| a.as_str().ok()).map(|s| one_line(s, 100));
    first.unwrap_or_else(|| one_line(&n.to_string(), 100))
}

impl ServerCertVerifier for Judge {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, chain: &[CertificateDer<'_>], host: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let sha256: String = Sha256::digest(cert).iter().map(|b| format!("{b:02x}")).collect();
        let why = match &self.trusted {
            Some(t) if *t == sha256 => return Ok(ServerCertVerified::assertion()),
            Some(_) => None,
            None => match self.system.verify_server_cert(cert, chain, host, ocsp, now) { Ok(ok) => return Ok(ok), Err(e) => Some(e) },
        };
        *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = self.describe(cert, &sha256, chain.is_empty(), why.as_ref());
        Err(why.unwrap_or(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)))
    }
    // Whoever shows a certificate still has to prove that it is theirs.
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> { self.system.verify_tls12_signature(message, cert, dss) }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> { self.system.verify_tls13_signature(message, cert, dss) }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> { self.system.supported_verify_schemes() }
}
