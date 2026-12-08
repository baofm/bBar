use crate::sdk::{Error, Result};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

pub(super) const HEADER_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn authorized(header: Option<&str>, secret: &str) -> bool {
    header
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|value| bool::from(value.as_bytes().ct_eq(secret.as_bytes())))
}

pub(super) async fn read_headers(
    stream: &mut (impl AsyncRead + Unpin),
    cancel: &CancellationToken,
    budget: Duration,
) -> Result<Option<(Vec<u8>, usize)>> {
    let read = async {
        let mut buffer = Vec::new();
        loop {
            let mut bytes = [0; 4096];
            let read = stream.read(&mut bytes).await?;
            if read == 0 {
                return Ok(None);
            }
            buffer.extend_from_slice(&bytes[..read]);
            if let Some(index) = buffer.windows(4).position(|part| part == b"\r\n\r\n") {
                let split = index + 4;
                if split > 16384 {
                    return Err(Error::limit("HTTP请求头过长"));
                }
                return Ok(Some((buffer, split)));
            }
            if buffer.len() > 16384 {
                return Err(Error::limit("HTTP请求头过长"));
            }
        }
    };
    tokio::select! {
        _ = cancel.cancelled() => Err(Error::cancelled()),
        result = tokio::time::timeout(budget, read) => result.unwrap_or_else(|_| Err(Error::new("TIMEOUT", "HTTP请求头读取超时"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn authentication_rejects_wrong_prefix_missing_and_partial_secrets() {
        assert!(authorized(Some("Bearer abc123"), "abc123"));
        for value in [
            None,
            Some("bearer abc123"),
            Some("Bearer abc12"),
            Some("Bearer abc1234"),
            Some("Bearer xbc123"),
            Some("Bearer abc124"),
        ] {
            assert!(!authorized(value, "abc123"));
        }
    }

    #[tokio::test]
    async fn headers_have_a_total_deadline_and_preserve_buffered_body() {
        let (mut writer, mut reader) = tokio::io::duplex(32768);
        writer
            .write_all(b"POST /mcp HTTP/1.1\r\n\r\n{}")
            .await
            .unwrap();
        let (buffer, split) = read_headers(&mut reader, &CancellationToken::new(), HEADER_TIMEOUT)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&buffer[split..], b"{}");
        writer.write_all(b"POST /mcp").await.unwrap();
        let error = read_headers(
            &mut reader,
            &CancellationToken::new(),
            Duration::from_millis(10),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "TIMEOUT");
    }

    #[tokio::test]
    async fn oversized_terminated_headers_and_cancelled_connections_are_rejected() {
        let (mut writer, mut reader) = tokio::io::duplex(32768);
        let mut bytes = vec![b'a'; 16384];
        bytes.extend_from_slice(b"\r\n\r\n");
        writer.write_all(&bytes).await.unwrap();
        assert!(
            read_headers(&mut reader, &CancellationToken::new(), HEADER_TIMEOUT)
                .await
                .is_err()
        );
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            read_headers(&mut reader, &cancel, HEADER_TIMEOUT)
                .await
                .unwrap_err()
                .code,
            "CANCELLED"
        );
    }
}
