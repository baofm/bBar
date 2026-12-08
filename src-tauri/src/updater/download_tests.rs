use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout},
};

async fn package_server(
    chunks: Vec<Vec<u8>>,
    interval: Duration,
    declared_size: Option<u64>,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/package", listener.local_addr().unwrap());
    let worker = tokio::spawn(async move {
        timeout(Duration::from_secs(10), async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
                assert!(request.len() < 8192);
            }
            let length = declared_size
                .map(|size| format!("Content-Length: {size}\r\n"))
                .unwrap_or_default();
            socket
                .write_all(
                    format!("HTTP/1.1 200 OK\r\n{length}Connection: close\r\n\r\n").as_bytes(),
                )
                .await
                .unwrap();
            for (index, chunk) in chunks.into_iter().enumerate() {
                if index > 0 {
                    sleep(interval).await;
                }
                if socket.write_all(&chunk).await.is_err() {
                    break;
                }
            }
        })
        .await
        .unwrap();
    });
    (address, worker)
}

#[tokio::test]
async fn progressing_download_outlives_total_deadline() {
    // Scale the old 180-second deadline down so this regression test is fast.
    // Both requests receive data continuously, but only the old policy fails.
    for total_deadline in [true, false] {
        let (address, server) =
            package_server(vec![vec![42]; 8], Duration::from_millis(100), Some(8)).await;
        let mut builder = client_builder()
            .no_proxy()
            .read_timeout(Duration::from_secs(1));
        if total_deadline {
            builder = builder.timeout(Duration::from_millis(300));
        }
        let response = builder.build().unwrap().get(address).send().await.unwrap();
        let mut progress = Vec::new();
        let result = read_package(response, 8, |bytes| progress.push(bytes)).await;
        if total_deadline {
            assert!(result.is_err());
            assert!(progress.last().is_some_and(|bytes| *bytes < 8));
        } else {
            assert_eq!(result.unwrap(), vec![42; 8]);
            assert_eq!(progress.last(), Some(&8));
        }
        server.abort();
    }
}

#[tokio::test]
async fn stalled_download_times_out_and_cancellation_still_interrupts_reads() {
    for cancel_download in [false, true] {
        let (address, server) =
            package_server(vec![vec![1], vec![2]], Duration::from_secs(3), Some(2)).await;
        let client = client_builder()
            .no_proxy()
            .read_timeout(Duration::from_millis(100))
            .build()
            .unwrap();
        let response = client.get(address).send().await.unwrap();
        let mut session = Session::default();
        let cancel = begin(&mut session, "downloading").unwrap();
        let mut downloaded = 0;
        let operation = read_package(response, 2, |bytes| {
            downloaded = bytes;
            if cancel_download {
                cancel.cancel();
            }
        });
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(CANCELLED.into()),
            result = operation => result,
        };
        assert_eq!(downloaded, 1);
        if cancel_download {
            assert_eq!(result.as_ref().unwrap_err(), CANCELLED);
        } else {
            assert!(result.as_ref().unwrap_err().contains("未收到数据"));
        }
        assert!(finish_download(&mut session, &cancel, result).is_none());
        assert_eq!(session.progress.phase, "available");
        assert_eq!(session.progress.error.is_none(), cancel_download);
        server.abort();
    }
}

#[tokio::test]
async fn streamed_packages_must_match_the_release_size() {
    for (declared, expected, message) in [
        (Some(3), 4, "安装包长度与 Release 不一致"),
        (None, 2, "安装包超过 Release 声明的大小"),
        (None, 4, "安装包未下载完整，请重试"),
    ] {
        let (address, server) = package_server(vec![vec![1, 2, 3]], Duration::ZERO, declared).await;
        let response = client_builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(address)
            .send()
            .await
            .unwrap();
        assert_eq!(
            read_package(response, expected, |_| {}).await.unwrap_err(),
            message
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn update_client_uses_configured_proxy() {
    const CHILD: &str = "BBAR_TEST_UPDATE_PROXY";
    if std::env::var_os(CHILD).is_some() {
        let error = client_builder()
            .connect_timeout(Duration::from_secs(2))
            .build()
            .unwrap()
            .get("https://updates.invalid/package")
            .send()
            .await
            .unwrap_err();
        assert!(error.is_connect());
        return;
    }

    // Give only the child test process a proxy; do not mutate the user's
    // environment or Windows Internet Settings, or race with other tests.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "updater::download_tests::update_client_uses_configured_proxy",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("HTTPS_PROXY", &proxy)
        .env("https_proxy", &proxy)
        .env("ALL_PROXY", &proxy)
        .env("all_proxy", &proxy)
        .env("NO_PROXY", "")
        .env("no_proxy", "")
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let server = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
            assert!(request.len() < 8192);
        }
        assert!(request.starts_with(b"CONNECT updates.invalid:443 HTTP/1.1\r\n"));
        socket
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
    };
    let (_, output) = timeout(Duration::from_secs(10), async {
        tokio::join!(server, command.output())
    })
    .await
    .expect("update client did not connect through the configured proxy");
    let output = output.unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
