//! Certificates for the mail ports and the setup page.

use crate::{
    config::{Certificates, Config},
    say,
    state::write_private,
    Result,
};
use futures_util::StreamExt;
use rustls_acme::{caches::DirCache, is_tls_alpn_challenge, AcmeConfig, ResolvesServerCertAcme};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::net::TcpStream;
use tokio_rustls::{
    rustls::{
        crypto::{aws_lc_rs, CryptoProvider},
        pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
        server::{ClientHello, ResolvesServerCert},
        sign::CertifiedKey,
        ClientConfig, RootCertStore, ServerConfig,
    },
    server::TlsStream,
    LazyConfigAcceptor, TlsAcceptor,
};

pub fn provider() -> Arc<CryptoProvider> { Arc::new(aws_lc_rs::default_provider()) }

/// A certificate from files, which can be replaced while the server runs.
#[derive(Debug)]
struct Current(Mutex<Arc<CertifiedKey>>);

impl ResolvesServerCert for Current {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> { Some(self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()) }
}

pub struct Tls {
    mail: TlsAcceptor,
    web: Arc<ServerConfig>,
    /// Answers the ACME service's question whether the name is ours.
    challenge: Option<Arc<ServerConfig>>,
    /// Shown on the setup page to compare with what an app says, only for a certificate made here.
    pub fingerprint: Option<String>,
}

fn read(cert: &Path, key: &Path) -> Result<Arc<CertifiedKey>> {
    let bad = |f: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", f.display());
    let chain: Vec<_> = CertificateDer::pem_file_iter(cert).and_then(Iterator::collect).map_err(|e| bad(cert, &e))?;
    let key_der = PrivateKeyDer::from_pem_file(key).map_err(|e| bad(key, &e))?;
    if chain.is_empty() { return Err(bad(cert, &"no certificate in it").into()) }
    Ok(Arc::new(CertifiedKey::from_der(chain, key_der, &provider()).map_err(|e| bad(cert, &e))?))
}

fn server(resolver: Arc<dyn ResolvesServerCert>, alpn: &[&[u8]]) -> Result<Arc<ServerConfig>> {
    let mut c = ServerConfig::builder_with_provider(provider()).with_safe_default_protocol_versions()?.with_no_client_auth().with_cert_resolver(resolver);
    c.alpn_protocols = alpn.iter().map(|a| a.to_vec()).collect();
    Ok(Arc::new(c))
}

impl Tls {
    pub fn new(c: &Config) -> Result<Arc<Self>> {
        let dir = c.data.join("tls");
        fs::create_dir_all(&dir)?;
        let (resolver, challenge, fingerprint): (Arc<dyn ResolvesServerCert>, _, _) = match &c.certificates {
            Certificates::Acme { email, directory, root } => {
                let (r, challenge) = acme(&c.host, email.as_deref(), directory.as_deref(), root.as_deref(), &dir.join("acme"))?;
                (r, Some(challenge), None)
            }
            Certificates::Files { cert, key } => {
                let current = Arc::new(Current(Mutex::new(read(cert, key)?)));
                tokio::spawn(follow(current.clone(), cert.clone(), key.clone()));
                (current, None, None)
            }
            Certificates::Own => {
                let (cert, key) = (dir.join(format!("{}.crt", c.host)), dir.join(format!("{}.key", c.host)));
                if !cert.exists() || !key.exists() {
                    let own = rcgen::generate_simple_self_signed([c.host.clone()])?;
                    write_private(&key, own.signing_key.serialize_pem().as_bytes())?;
                    write_private(&cert, own.cert.pem().as_bytes())?;
                }
                let k = read(&cert, &key)?;
                let print: Vec<String> = Sha256::digest(&k.cert[0]).iter().map(|b| format!("{b:02X}")).collect();
                (Arc::new(Current(Mutex::new(k))), None, Some(print.join(":")))
            }
        };
        Ok(Arc::new(Self { mail: server(resolver.clone(), &[])?.into(), web: server(resolver, &[b"http/1.1"])?, challenge, fingerprint }))
    }

    pub fn mail(&self) -> &TlsAcceptor { &self.mail }

    /// The handshake of the setup page. `None` when it was only the ACME service asking.
    pub async fn web(&self, tcp: TcpStream) -> std::io::Result<Option<TlsStream<TcpStream>>> {
        let start = LazyConfigAcceptor::new(Default::default(), tcp).await?;
        if let Some(c) = self.challenge.as_ref().filter(|_| is_tls_alpn_challenge(&start.client_hello())) {
            use tokio::io::AsyncWriteExt;
            start.into_stream(c.clone()).await?.shutdown().await?;
            return Ok(None);
        }
        start.into_stream(self.web.clone()).await.map(Some)
    }
}

/// Reads the files again when they change, as certificates are renewed every few weeks.
async fn follow(current: Arc<Current>, cert: std::path::PathBuf, key: std::path::PathBuf) {
    let when = |f: &Path| fs::metadata(f).and_then(|m| m.modified()).ok();
    let mut seen = (when(&cert), when(&key));
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let now = (when(&cert), when(&key));
        if now == seen { continue }
        match read(&cert, &key) {
            Ok(k) => { *current.0.lock().unwrap_or_else(|e| e.into_inner()) = k; seen = now; say!("tls: the new certificate is in use"); }
            // Perhaps only one of the two is there yet. The old one stays in use.
            Err(e) => say!("tls: the new certificate cannot be used yet: {e}"),
        }
    }
}

type AcmeParts = (Arc<ResolvesServerCertAcme>, Arc<ServerConfig>);

fn acme(host: &str, email: Option<&str>, directory: Option<&str>, root: Option<&Path>, cache: &Path) -> Result<AcmeParts> {
    let mut c = AcmeConfig::new_with_provider([host], provider()).directory_lets_encrypt(true);
    if let Some(e) = email { c = c.contact_push(format!("mailto:{e}")) }
    if let Some(d) = directory { c = c.directory(d) }
    if let Some(r) = root {
        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_file_iter(r)? { roots.add(cert?)?; }
        c = c.client_tls_config(Arc::new(ClientConfig::builder_with_provider(provider()).with_safe_default_protocol_versions()?.with_root_certificates(roots).with_no_client_auth()));
    }
    let mut state = c.cache(DirCache::new(cache.to_owned())).state();
    let parts = (state.resolver(), state.challenge_rustls_config());
    tokio::spawn(async move {
        while let Some(e) = state.next().await {
            match e { Ok(ok) => say!("tls: {ok:?}"), Err(e) => say!("tls: {e}") }
        }
    });
    Ok(parts)
}
