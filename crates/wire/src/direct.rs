//! A direct relay terminates TLS itself. Trust starts with the raw public key
//! fingerprint in an out-of-band setup code, never a public CA or a first use.
//! Each side proves possession on every connection. Authorization against the
//! active roster follows the handshake, before the WebSocket upgrade.
use crate::link::Credential;
use ::aws_lc_rs::signature::{ML_DSA_65_SIGNING, PqdsaKeyPair};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig,
    SignatureScheme,
    client::{
        AlwaysResolvesClientRawPublicKeys, Resumption,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{
        CryptoProvider,
        aws_lc_rs::{self, cipher_suite, kx_group},
        verify_tls13_signature_with_raw_key,
    },
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime},
    server::{
        AlwaysResolvesServerRawPublicKeys, NoServerSessionStorage,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    sign::CertifiedKey,
};
use sha2::{Digest, Sha256};
use std::sync::{Arc, OnceLock};

const SCHEME: SignatureScheme = SignatureScheme::ML_DSA_65;

fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER
        .get_or_init(|| {
            let mut provider = aws_lc_rs::default_provider();
            provider.kx_groups = vec![kx_group::X25519MLKEM768];
            provider.cipher_suites = vec![
                cipher_suite::TLS13_AES_256_GCM_SHA384,
                cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
            ];
            Arc::new(provider)
        })
        .clone()
}

fn fingerprint(spki: &CertificateDer<'_>) -> Credential {
    Sha256::digest(spki.as_ref()).into()
}

pub struct Identity(Arc<CertifiedKey>);

impl Identity {
    /// Seeds must be independent random values, dedicated to one TLS identity.
    pub fn from_seed(seed: &[u8; 32]) -> Result<Self, Error> {
        let invalid = || Error::General("Invalid relay signing key.".into());
        if *seed == [0; 32] {
            return Err(invalid());
        }
        let pair = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed).map_err(|_| invalid())?;
        let der = pair.to_pkcs8v1().map_err(|_| invalid())?;
        let key = aws_lc_rs::sign::any_supported_type(&PrivateKeyDer::Pkcs8(der.as_ref().into()))?;
        let raw = key.public_key().ok_or_else(invalid)?.as_ref().to_vec();
        Ok(Self(Arc::new(CertifiedKey::new(vec![raw.into()], key))))
    }

    pub fn fingerprint(&self) -> Credential {
        fingerprint(&self.0.cert[0])
    }

    pub fn client(self, pin: Credential) -> Result<ClientConfig, Error> {
        let mut config = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned(pin)))
            .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(self.0)));
        config.resumption = Resumption::disabled();
        config.enable_early_data = false;
        Ok(config)
    }

    pub fn server(self) -> Result<ServerConfig, Error> {
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(Arc::new(VerifyDeviceKey))
            .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(self.0)));
        config.session_storage = Arc::new(NoServerSessionStorage {});
        config.send_tls13_tickets = 0;
        config.max_early_data_size = 0;
        Ok(config)
    }
}

/// Only take the peer identity from a completed, mutually authenticated session.
pub fn device(session: &rustls::ServerConnection) -> Option<Credential> {
    if session.is_handshaking() {
        return None;
    }
    let [peer] = session.peer_certificates()? else {
        return None;
    };
    Some(fingerprint(peer))
}

#[derive(Debug)]
struct Pinned(Credential);

#[derive(Debug)]
struct VerifyDeviceKey;

fn denied() -> Error {
    Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)
}

// Both rustls verifier traits must demand the same raw key extension and verify
// the TLS transcript. Never substitute a pin comparison for CertificateVerify.
macro_rules! require_signature {
    () => {
        fn requires_raw_public_keys(&self) -> bool {
            true
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            vec![SCHEME]
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            Err(denied())
        }
        fn verify_tls13_signature(
            &self,
            message: &[u8],
            raw: &CertificateDer<'_>,
            signature: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            if signature.scheme != SCHEME {
                return Err(denied());
            }
            verify_tls13_signature_with_raw_key(
                message,
                &SubjectPublicKeyInfoDer::from(raw.as_ref()),
                signature,
                &provider().signature_verification_algorithms,
            )
        }
    };
}

impl ServerCertVerifier for Pinned {
    require_signature!();
    fn verify_server_cert(
        &self,
        raw: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        ocsp: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if !chain.is_empty() || !ocsp.is_empty() || fingerprint(raw) != self.0 {
            return Err(denied());
        }
        Ok(ServerCertVerified::assertion())
    }
}

impl ClientCertVerifier for VerifyDeviceKey {
    require_signature!();
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn client_auth_mandatory(&self) -> bool {
        true
    }
    fn verify_client_cert(
        &self,
        raw: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        // No chain or CA. The provider verifies the ML-DSA signature directly
        // with this SPKI. The relay then looks up this exact key for the route.
        if !chain.is_empty() || raw.is_empty() || raw.len() > 4096 {
            return Err(denied());
        }
        Ok(ClientCertVerified::assertion())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use rustls::{
        ClientConnection, Connection, HandshakeKind, NamedGroup, ProtocolVersion, ServerConnection,
    };

    fn negotiate(
        client: ClientConfig,
        server: ServerConfig,
    ) -> Result<(Connection, Connection), Error> {
        let mut a = Connection::Client(ClientConnection::new(
            Arc::new(client),
            "relay.test".try_into().unwrap(),
        )?);
        let mut b = Connection::Server(ServerConnection::new(Arc::new(server))?);
        for _ in 0..8 {
            if !a.is_handshaking() && !b.is_handshaking() {
                return Ok((a, b));
            }
            for reverse in [false, true] {
                let (from, to) = if reverse {
                    (&mut b, &mut a)
                } else {
                    (&mut a, &mut b)
                };
                while from.wants_write() {
                    let mut data = Vec::new();
                    from.write_tls(&mut data).unwrap();
                    let mut unread = data.as_slice();
                    while !unread.is_empty() {
                        assert_ne!(to.read_tls(&mut unread).unwrap(), 0);
                        to.process_new_packets()?;
                    }
                }
            }
        }
        panic!("TLS handshake stalled")
    }

    fn configs() -> (ClientConfig, ServerConfig) {
        let host = Identity::from_seed(&[1; 32]).unwrap();
        let client = Identity::from_seed(&[2; 32])
            .unwrap()
            .client(host.fingerprint())
            .unwrap();
        (client, host.server().unwrap())
    }

    #[test]
    fn peers_prove_their_pinned_keys_on_a_fresh_hybrid_connection() {
        let (client, server) = configs();
        let (client, server) = negotiate(client, server).unwrap();
        for session in [&client, &server] {
            assert_eq!(session.protocol_version(), Some(ProtocolVersion::TLSv1_3));
            assert_eq!(
                session.negotiated_key_exchange_group().unwrap().name(),
                NamedGroup::X25519MLKEM768
            );
            assert_eq!(session.handshake_kind(), Some(HandshakeKind::Full));
        }
        let Connection::Server(server) = server else {
            unreachable!()
        };
        assert_eq!(
            device(&server),
            Some(Identity::from_seed(&[2; 32]).unwrap().fingerprint())
        );
    }

    #[test]
    fn a_different_server_cannot_collect_a_device_identity() {
        let (client, _) = configs();
        let other = Identity::from_seed(&[3; 32]).unwrap().server().unwrap();
        assert!(matches!(
            negotiate(client, other),
            Err(Error::InvalidCertificate(_))
        ));
    }

    #[test]
    fn a_public_key_alone_never_proves_possession() {
        let wrong = Identity::from_seed(&[3; 32]).unwrap();
        let mismatched = |value| {
            let public = Identity::from_seed(&[value; 32]).unwrap();
            Identity(Arc::new(CertifiedKey::new(
                public.0.cert.clone(),
                wrong.0.key.clone(),
            )))
        };
        let (client, server) = configs();
        assert!(negotiate(client, mismatched(1).server().unwrap()).is_err());
        let pin = Identity::from_seed(&[1; 32]).unwrap().fingerprint();
        assert!(negotiate(mismatched(2).client(pin).unwrap(), server).is_err());
    }

    #[test]
    fn requires_a_client_key() {
        let (mut client, server) = configs();
        client.client_auth_cert_resolver = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth()
            .client_auth_cert_resolver;
        assert!(negotiate(client, server).is_err());
    }

    #[test]
    fn no_classical_only_exchange() {
        let (client, _) = configs();
        let mut classical = aws_lc_rs::default_provider();
        classical.kx_groups = vec![kx_group::X25519];
        let key = Identity::from_seed(&[1; 32]).unwrap();
        let server = ServerConfig::builder_with_provider(Arc::new(classical))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_client_cert_verifier(Arc::new(VerifyDeviceKey))
            .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(key.0)));
        assert!(negotiate(client, server).is_err());
    }
}
