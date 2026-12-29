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

    /// Lewat UDP langsung, atau lewat relay-nya sendiri bila UDP diblokir.
    pub async fn addr(&self) -> Result<EndpointAddr> {
        let mut a = EndpointAddr::new(self.id).with_relay_url(self.relay_url()?);
        let host = self.host.trim_matches(['[', ']']);
        for ip in tokio::net::lookup_host((host, self.id_port())).await.with_context(|| format!("alamat server {host} tidak ditemukan"))? { a = a.with_ip_addr(ip); }
        Ok(a)
    }

    pub fn tls(&self) -> CaTlsConfig {
        let key = *self.id.as_bytes();
        CaTlsConfig::custom_server_cert_verifier(Arc::new(move |provider| Ok(Arc::new(Pinned { key, provider }))))
    }
}

/// Hanya menerima server yang memegang kunci di kode server. Isi sertifikat
/// diabaikan; yang membuktikan identitas adalah tanda tangan handshake, yang
/// diperiksa langsung terhadap kunci itu. Jadi tidak perlu domain maupun CA.
#[derive(Debug)]
struct Pinned { key: [u8; 32], provider: Arc<CryptoProvider> }

/// Awalan DER untuk kunci publik Ed25519 (RFC 8410).
const ED25519_SPKI: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, _: &CertificateDer, _: &[CertificateDer], _: &ServerName, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("server harus memakai TLS 1.3".into()))
    }

    fn verify_tls13_signature(&self, msg: &[u8], _: &CertificateDer, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        let spki = SubjectPublicKeyInfoDer::from([&ED25519_SPKI[..], &self.key].concat());
        verify_tls13_signature_with_raw_key(msg, &spki, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> { vec![SignatureScheme::ED25519] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_survives_copy_paste_and_rejects_damage() {
        let c = ServerCode { host: "203.0.113.7".into(), port: 443, id: iroh::SecretKey::generate().public(), token: "abc123".into() };
        let s = c.to_string();
        assert_eq!(format!(" {s}\n").parse::<ServerCode>().unwrap(), c);
        for bad in ["", "203.0.113.7:443", &s[..s.len() - 8], &s.replace(":443", ""), &s.replace(":443", ":65535")] { assert!(bad.parse::<ServerCode>().is_err(), "{bad}"); }
    }
}
