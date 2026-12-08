//! Host HTTP defaults shared by plugin requests, downloads and update checks.

use rustls::{ClientConfig, RootCertStore};
use std::sync::Arc;

fn tls_config(roots: RootCertStore) -> ClientConfig {
    let mut tls =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("ring supports the default TLS protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
    // The host enables HTTP/1.1 only; preconfigured backends supply their own ALPN.
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    tls
}

pub fn builder() -> reqwest::ClientBuilder {
    // reqwest 0.13 defaults to the platform verifier. Keep the Mozilla roots
    // used by 0.12's rustls-tls feature, with normal chain and hostname checks.
    // reqwest and this module must resolve to the same rustls version.
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    reqwest::Client::builder().tls_backend_preconfigured(tls_config(roots))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use std::{net::SocketAddr, time::Duration};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn server(
        certificate: &rcgen::CertifiedKey<rcgen::KeyPair>,
    ) -> (SocketAddr, tokio::task::JoinHandle<std::io::Result<()>>) {
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.cert.der().clone()],
            PrivatePkcs8KeyDer::from(certificate.signing_key.serialize_der()).into(),
        )
        .unwrap();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let worker = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(5), async move {
                let (socket, _) = listener.accept().await?;
                let mut stream = tokio_rustls::TlsAcceptor::from(Arc::new(tls))
                    .accept(socket)
                    .await?;
                assert_eq!(stream.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
                let mut request = [0; 4096];
                stream.read(&mut request).await?;
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .await?;
                stream.shutdown().await
            })
            .await
            .expect("local TLS server timed out")
        });
        (address, worker)
    }

    #[tokio::test]
    async fn host_https_rejects_untrusted_certificates() {
        let certificate = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let (address, worker) = server(&certificate).await;
        let error = builder()
            .no_proxy()
            .resolve("localhost", address)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
            .get(format!("https://localhost:{}/", address.port()))
            .send()
            .await
            .unwrap_err();
        assert!(format!("{error:?}").contains("UnknownIssuer"), "{error:?}");
        assert!(worker.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn https_accepts_trusted_certificates_but_rejects_wrong_hostnames() {
        let certificate = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        for host in ["localhost", "127.0.0.1"] {
            let (address, worker) = server(&certificate).await;
            let mut roots = RootCertStore::empty();
            roots.add(certificate.cert.der().clone()).unwrap();
            let response = builder()
                .tls_backend_preconfigured(tls_config(roots))
                .no_proxy()
                .resolve("localhost", address)
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap()
                .get(format!("https://{host}:{}/", address.port()))
                .send()
                .await;
            if host == "localhost" {
                assert_eq!(response.unwrap().text().await.unwrap(), "ok");
                worker.await.unwrap().unwrap();
            } else {
                let error = response.unwrap_err();
                assert!(
                    format!("{error:?}").contains("NotValidForName"),
                    "{error:?}"
                );
                assert!(worker.await.unwrap().is_err());
            }
        }
    }
}
