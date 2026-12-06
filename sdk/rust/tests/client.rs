// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use partly::{Client, Context, Error, UrlParseError};
use std::time::Duration;

#[test]
fn build_validates_without_a_runtime_or_network() {
    assert!(
        Client::builder()
            .url("https://127.0.0.1:1")
            .environment("development")
            .application_id("app_test")
            .secret_key("key")
            .build()
            .is_ok()
    );
    for url in [
        "ftp://host",
        "http://name:password@host",
        "http://@host",
        "http://host/path",
        "http://host?x",
        "http://host#x",
        " http://host",
        "http://host\\path",
    ] {
        assert!(
            Client::builder()
                .url(url)
                .environment("development")
                .application_id("app_test")
                .secret_key("key")
                .build()
                .is_err(),
            "{url}"
        );
    }
    assert!(
        Client::builder()
            .url("http://localhost")
            .environment("development")
            .application_id("app_test")
            .secret_key("key\n")
            .build()
            .is_err()
    );
    assert!(
        Client::builder()
            .url("http://localhost")
            .environment("development")
            .application_id("app_test")
            .secret_key("key")
            .timeout(Duration::ZERO)
            .build()
            .is_err()
    );
}

#[test]
fn url_parse_errors_preserve_their_type_and_source_without_credentials() {
    use std::error::Error as _;

    for (url, expected) in [
        ("not-a-url", UrlParseError::RelativeUrlWithoutBase),
        ("http://", UrlParseError::EmptyHost),
        (
            "https://user:private-url-secret@host:invalid",
            UrlParseError::InvalidPort,
        ),
    ] {
        let error = Client::builder()
            .url(url)
            .environment("development")
            .application_id("app_test")
            .secret_key("private-api-key")
            .build()
            .err()
            .expect("invalid URL must fail");
        assert!(matches!(&error, Error::UrlParse(cause) if *cause == expected));
        let source = error.source().unwrap();
        assert_eq!(source.downcast_ref::<UrlParseError>(), Some(&expected));
        let details = format!("{error} {error:?} {source} {source:?}");
        assert!(!details.contains("private-url-secret"));
        assert!(!details.contains("private-api-key"));
        assert!(!details.contains("HTTP(S)"));
    }
    for url in [
        "ftp://host",
        "https://host/path",
        "https://user:private-url-secret@host",
    ] {
        let error = Client::builder()
            .url(url)
            .environment("development")
            .application_id("app_test")
            .secret_key("key")
            .build()
            .err()
            .expect("unsupported origin must fail");
        assert!(matches!(error, Error::Configuration(_)));
        assert!(error.source().is_none());
        assert!(!format!("{error} {error:?}").contains("private-url-secret"));
    }
}

#[tokio::test]
async fn lifecycle_errors_do_not_need_a_policy() {
    let client = Client::builder()
        .url("http://127.0.0.1:1")
        .environment("development")
        .application_id("app_test")
        .secret_key("key")
        .build()
        .unwrap();
    assert!(matches!(
        client.evaluate("flag", &Context::new()),
        Err(Error::PolicyNotReady)
    ));
    assert!(matches!(
        client.explain("flag", &Context::new()),
        Err(Error::PolicyNotReady)
    ));
    assert!(matches!(client.refresh().await, Err(Error::PolicyNotReady)));
    client.close().await.unwrap();
    client.close().await.unwrap();
    assert!(matches!(client.init().await, Err(Error::ClientClosed)));
    assert!(matches!(client.refresh().await, Err(Error::ClientClosed)));
}

#[tokio::test]
async fn closing_cancels_an_initial_download_without_waiting_for_timeout() {
    use tokio::{io::AsyncReadExt, net::TcpListener, sync::oneshot, time::timeout};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (seen, received) = oneshot::channel();
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 2048];
        assert!(socket.read(&mut buffer).await.unwrap() > 0);
        seen.send(()).unwrap();
        socket.read(&mut buffer).await.unwrap()
    });
    let client = std::sync::Arc::new(
        Client::builder()
            .url(format!("http://{address}"))
            .environment("development")
            .application_id("app_test")
            .secret_key("key")
            .build()
            .unwrap(),
    );
    // The separate request task lets close run while init is waiting for a response.
    let requesting = client.clone();
    let init = tokio::spawn(async move { requesting.init().await });
    timeout(Duration::from_secs(2), received)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(1), client.close())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(init.await.unwrap(), Err(Error::ClientClosed)));
    peer.abort();
}

#[tokio::test]
async fn invalid_policy_errors_redact_response_values_and_retain_policy_and_etag() {
    use partly::Decision;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::{sleep, timeout},
    };

    const SENTINEL: &str = "private-response-value";
    let policy = serde_json::json!({
        "schema_version": 1, "application_id": "app_test", "project": "default", "environment": "development",
        "revision": 1, "flags": {"flag": {"mode": "enabled"}}
    });
    let accepted_body = policy.to_string();
    let mut invalid = policy;
    invalid["flags"]["flag"]["mode"] = SENTINEL.into();
    let rejected_body = invalid.to_string();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let peer = tokio::spawn(async move {
        for index in 0.. {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
            let (body, etag) = if index == 0 {
                assert!(!request.contains("if-none-match:"));
                (&accepted_body, "accepted")
            } else {
                assert!(request.contains("if-none-match: \"accepted\"\r\n"));
                (&rejected_body, "rejected")
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"{etag}\"\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let client = Client::builder()
        .url(format!("http://{address}"))
        .environment("development")
        .application_id("app_test")
        .secret_key("key")
        .poll_interval(Duration::from_millis(20))
        .timeout(Duration::from_secs(1))
        .build()
        .unwrap();
    let assert_redacted = |error: &Error| {
        assert!(matches!(error, Error::InvalidPolicy(_)));
        assert!(!error.to_string().contains(SENTINEL));
        assert!(!format!("{error:?}").contains(SENTINEL));
    };

    client.init().await.unwrap();
    assert_redacted(&client.refresh().await.unwrap_err());
    assert_eq!(
        client.evaluate("flag", &Context::new()).unwrap(),
        Decision::Enabled
    );
    let background_error = timeout(Duration::from_secs(2), async {
        loop {
            if let Some(error) = client.last_refresh_error() {
                break error;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_redacted(&background_error);
    // This request also verifies the accepted ETag survived the background failure.
    assert_redacted(&client.refresh().await.unwrap_err());
    assert_redacted(&client.last_refresh_error().unwrap());
    client.close().await.unwrap();
    assert_eq!(
        client.evaluate("flag", &Context::new()).unwrap(),
        Decision::Enabled
    );
    peer.abort();
    assert!(peer.await.unwrap_err().is_cancelled());
}

#[test]
fn application_scope_is_required_and_validated() {
    for value in ["", "Bad", "app name", "app\n"] {
        assert!(
            Client::builder()
                .url("http://localhost")
                .secret_key("key")
                .environment("development")
                .application_id(value)
                .build()
                .is_err()
        );
        assert!(
            Client::builder()
                .url("http://localhost")
                .secret_key("key")
                .environment(value)
                .application_id("app_test")
                .build()
                .is_err()
        );
    }
    assert!(
        Client::builder()
            .url("http://localhost")
            .secret_key("key")
            .build()
            .is_err()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn configured_cache_restores_only_after_transient_errors() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    let make_client = || {
        Client::builder()
            .url(&origin)
            .environment("dev")
            .application_id("app")
            .secret_key("key")
            .cache_dir(&cache_dir)
            .build()
            .unwrap()
    };
    let seed = make_client();
    assert!(!cache_dir.exists());
    let body = r#"{"schema_version":1,"project":"default","environment":"dev","application_id":"app","revision":2,"flags":{"checkout":{"mode":"enabled"}}}"#;
    let peer = tokio::spawn(async move {
        for (status, bytes) in [
            ("200 OK", body),
            ("429 Busy", ""),
            ("401 Unauthorized", ""),
            ("200 OK", "{"),
        ] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            assert!(socket.read(&mut request).await.unwrap() > 0);
            socket.write_all(format!("HTTP/1.1 {status}\r\nETag: \"tag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}", bytes.len()).as_bytes()).await.unwrap();
        }
    });
    seed.init().await.unwrap();
    assert_eq!(seed.last_cache_error(), None);
    seed.close().await.unwrap();
    let restored = make_client();
    restored.init().await.unwrap();
    assert!(restored.has_flag("checkout").unwrap());
    assert!(restored.last_confirmed_at().is_some());
    assert!(restored.last_refresh_error().is_some());
    restored.close().await.unwrap();
    for auth in [true, false] {
        let denied = make_client();
        let err = denied.init().await.unwrap_err();
        assert!(if auth {
            matches!(err, Error::Authentication)
        } else {
            matches!(err, Error::InvalidPolicy(_))
        });
        assert!(matches!(
            denied.has_flag("checkout"),
            Err(Error::PolicyNotReady)
        ));
        denied.close().await.unwrap();
    }
    peer.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn unchanged_policy_repairs_a_temporary_cache_write_failure() {
    use partly::cache::PolicyCache;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("private");
    let writer = PolicyCache::new(&cache, &origin, "dev", "app", "key").unwrap();
    writer.run("check", "", &[]).unwrap();
    let make_client = || {
        Client::builder()
            .url(&origin)
            .environment("dev")
            .application_id("app")
            .secret_key("key")
            .cache_dir(&cache)
            .build()
            .unwrap()
    };
    let peer = tokio::spawn(async move {
        let body = r#"{"schema_version":1,"project":"default","environment":"dev","application_id":"app","revision":1,"flags":{}}"#;
        for _ in 0..3 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut headers = tokio::io::BufReader::new(&mut socket);
            let mut line = String::new();
            let mut conditional = false;
            loop {
                assert!(headers.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                conditional |= line.to_ascii_lowercase().starts_with("if-none-match:");
                line.clear();
            }
            let (status, bytes) = if conditional {
                ("304 Not Modified", "")
            } else {
                ("200 OK", body)
            };
            socket.write_all(format!("HTTP/1.1 {status}\r\nETag: \"one\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}", bytes.len()).as_bytes()).await.unwrap();
        }
    });
    let client = make_client();
    client.init().await.unwrap();
    assert_eq!(client.last_cache_error(), Some("cache unavailable"));
    drop(writer);
    assert!(client.refresh().await.unwrap());
    assert_eq!(client.last_cache_error(), None);
    assert!(!client.refresh().await.unwrap());
    client.close().await.unwrap();
    peer.await.unwrap();
    let restarted = make_client();
    restarted.init().await.unwrap();
    assert!(!restarted.has_flag("unassigned").unwrap());
    restarted.close().await.unwrap();
}
