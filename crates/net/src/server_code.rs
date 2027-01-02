//! "Kode server": satu teks berisi alamat, kunci publik, dan token server.
//! Bentuknya `alamat:port#kunci.token`.
use anyhow::{Context, Result, ensure};
use iroh::tls::CaTlsConfig;
use iroh::{EndpointAddr, EndpointId, RelayConfig, RelayMap, RelayUrl};
use iroh_relay::RelayQuicConfig;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls13_signature_with_raw_key};
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCode { pub host: String, pub port: u16, pub id: EndpointId, pub token: String }

impl fmt::Display for ServerCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "{}:{}#{}.{}", self.host, self.port, self.id, self.token) }
}

impl FromStr for ServerCode {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        let bad = "kode server tidak lengkap; salin seluruhnya dari server";
        let (place, key) = s.trim().split_once('#').context(bad)?;
        let (host, port) = place.rsplit_once(':').context(bad)?;
        let (id, token) = key.split_once('.').context(bad)?;
        ensure!(!host.is_empty() && !token.is_empty(), bad);
        let port: u16 = port.parse().context(bad)?;
        ensure!((1..u16::MAX).contains(&port), "port server tidak valid");
        Ok(Self { host: host.into(), port, id: id.parse().context(bad)?, token: token.into() })
    }
}

impl ServerCode {
    /// TCP untuk relay, dan UDP untuk mengetahui alamat publik, di port yang sama.
    pub fn relay_url(&self) -> Result<RelayUrl> { Ok(format!("https://{}:{}", self.host, self.port).parse()?) }

    /// UDP untuk pencarian ID.
    pub fn id_port(&self) -> u16 { self.port + 1 }

    pub fn relay_map(&self) -> Result<RelayMap> {
        Ok(RelayConfig::new(self.relay_url()?, Some(RelayQuicConfig::new(self.port))).with_auth_token(self.token.clone()).into())
    }

    /// Lewat UDP langsung ke `ips`, atau lewat relay-nya sendiri bila UDP
    /// diblokir atau alamatnya belum diketahui.
    pub fn addr(&self, ips: &[IpAddr]) -> Result<EndpointAddr> {
        let a = EndpointAddr::new(self.id).with_relay_url(self.relay_url()?);
        Ok(ips.iter().fold(a, |a, ip| a.with_ip_addr((*ip, self.id_port()).into())))
    }

    pub fn tls(&self) -> CaTlsConfig { self.tls_trusting(CaTlsConfig::embedded()) }

    /// `web`: CA yang dipercaya untuk sertifikat domain, selain CA yang dipercaya sistem.
    pub fn tls_trusting(&self, web: CaTlsConfig) -> CaTlsConfig {
        let spki = [&ED25519_SPKI[..], self.id.as_bytes()].concat();
        CaTlsConfig::custom_server_cert_verifier(Arc::new(move |provider| {
            Ok(Arc::new(Pinned { spki: spki.clone(), web: web.server_cert_verifier(provider.clone())?, system: system(&provider), provider }))
        }))
    }
}

/// Menerima server yang memegang kunci di kode server, tanpa domain maupun CA.
/// Di belakang nginx yang terlihat adalah sertifikat domainnya, jadi itu
/// diperiksa seperti browser: juga terhadap CA yang dipasang di sistem, karena VPN
/// dan firewall kantor sering membuka HTTPS dengan CA-nya sendiri. Isi sesi dan pencarian ID tidak bergantung pada
/// pemeriksaan ini; keduanya terenkripsi sampai ujung.
#[derive(Debug)]
struct Pinned { spki: Vec<u8>, web: Arc<dyn ServerCertVerifier>, /** CA yang dipercaya sistem. */ system: Option<Arc<dyn ServerCertVerifier>>, provider: Arc<CryptoProvider> }

/// Android hanya mempercayai CA pasangan pengguna bila aplikasinya memintanya, dan
/// pemeriksanya perlu kelas Java sendiri; di sana daftar bawaan sudah cukup.
fn system(provider: &Arc<CryptoProvider>) -> Option<Arc<dyn ServerCertVerifier>> {
    #[cfg(not(target_os = "android"))]
    return CaTlsConfig::system().server_cert_verifier(provider.clone()).inspect_err(|e| tracing::warn!("CA sistem tidak bisa dibaca: {e}")).ok();
    #[cfg(target_os = "android")]
    { let _ = provider; None }
}

impl Pinned {
    /// Sertifikat yang memuat kunci ini tapi milik orang lain tetap gagal:
    /// tanda tangan handshake-nya diperiksa terhadap kunci itu.
    fn is_ours(&self, cert: &CertificateDer) -> bool { cert.windows(self.spki.len()).any(|w| w == self.spki) }
}

/// Awalan DER untuk kunci publik Ed25519 (RFC 8410).
const ED25519_SPKI: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, cert: &CertificateDer, chain: &[CertificateDer], name: &ServerName, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if self.is_ours(cert) { return Ok(ServerCertVerified::assertion()); }
        self.web.verify_server_cert(cert, chain, name, ocsp, now).or_else(|e| match &self.system { Some(s) => s.verify_server_cert(cert, chain, name, ocsp, now).map_err(|_| e), None => Err(e) })
    }

    fn verify_tls12_signature(&self, msg: &[u8], cert: &CertificateDer, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        if self.is_ours(cert) { return Err(rustls::Error::General("server harus memakai TLS 1.3".into())); }
        self.web.verify_tls12_signature(msg, cert, dss)
    }

    fn verify_tls13_signature(&self, msg: &[u8], cert: &CertificateDer, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        if !self.is_ours(cert) { return self.web.verify_tls13_signature(msg, cert, dss); }
        verify_tls13_signature_with_raw_key(msg, &SubjectPublicKeyInfoDer::from(&self.spki[..]), dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let mut all = self.web.supported_verify_schemes();
        if !all.contains(&SignatureScheme::ED25519) { all.push(SignatureScheme::ED25519); }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// VPN kantor yang membuka HTTPS memakai sertifikat dari CA yang dipasang di sistem.
    #[test]
    fn a_certificate_from_a_ca_installed_in_the_system_is_accepted() {
        let provider = iroh_relay::tls::default_provider();
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca = rcgen::CertificateParams::new(vec![]).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_cert = ca.self_signed(&ca_key).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["server.contoh".to_string()]).unwrap().signed_by(&key, &rcgen::Issuer::from_params(&ca, &ca_key)).unwrap();
        let of = |c: CaTlsConfig| c.server_cert_verifier(provider.clone()).unwrap();
        let check = |system: Option<Arc<dyn ServerCertVerifier>>, name: &'static str| {
            Pinned { spki: vec![0; 44], web: of(CaTlsConfig::embedded()), system, provider: provider.clone() }.verify_server_cert(leaf.der(), &[], &name.try_into().unwrap(), &[], UnixTime::now()).is_ok()
        };
        let trusted = || Some(of(CaTlsConfig::custom_roots([ca_cert.der().clone()])));
        assert!(check(trusted(), "server.contoh"));
        assert!(!check(trusted(), "lain.contoh"), "nama yang salah diterima");
        assert!(!check(None, "server.contoh"), "CA yang tidak dikenal siapa pun diterima");
        assert!(!check(system(&provider), "server.contoh"), "CA yang tidak dipasang diterima");
    }

    #[test]
    fn code_survives_copy_paste_and_rejects_damage() {
        let c = ServerCode { host: "203.0.113.7".into(), port: 443, id: iroh::SecretKey::generate().public(), token: "abc123".into() };
        let s = c.to_string();
        assert_eq!(format!(" {s}\n").parse::<ServerCode>().unwrap(), c);
        for bad in ["", "203.0.113.7:443", &s[..s.len() - 8], &s.replace(":443", ""), &s.replace(":443", ":65535")] { assert!(bad.parse::<ServerCode>().is_err(), "{bad}"); }
    }
}
