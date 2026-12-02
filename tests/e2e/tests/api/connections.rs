// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Elastic-2.0

use crate::support::{Result, Server, Tls, connection};
use futures_util::future::join_all;
use std::{io, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    time::{Instant, timeout},
};

const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

#[derive(Clone, Copy)]
enum Stall {
    Silent,
    Headers,
    HeaderDrip,
    PrefaceDrip,
    Http2FrameDrip,
}

fn frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = (payload.len() as u32).to_be_bytes()[1..].to_vec();
    bytes.extend([kind, flags]);
    bytes.extend(stream.to_be_bytes());
    bytes.extend(payload);
    bytes
}

async fn fresh_status(server: &Server) -> Result<String> {
    // Always create a new TCP connection; a pooled connection would bypass the cap.
    let mut stream = connection(server).await?;
    stream
        .write_all(
            format!(
                "GET /api/status HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
                server.port
            )
            .as_bytes(),
        )
        .await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    Ok(response)
}

async fn stalled_connections_expire(stall: Stall, https: bool) -> Result {
    let mut server = Server::new()?;
    let tls = Tls::new("127.0.0.1", false)?;
    if https {
        tls.configure(&mut server);
    }
    server.start().await?;
    assert!(fresh_status(&server).await?.starts_with("HTTP/1.1 200"));
    let started = Instant::now();
    let payload = match stall {
        Stall::Silent => vec![],
        Stall::Headers | Stall::HeaderDrip => format!(
            "GET /api/status HTTP/1.1\r\nHost: localhost:{}\r\nX-Padding: ",
            server.port
        )
        .into_bytes(),
        Stall::PrefaceDrip => vec![PREFACE[0]],
        Stall::Http2FrameDrip => {
            let mut bytes = PREFACE.to_vec();
            bytes.extend(frame(4, 0, 0, &[]));
            // A valid-sized HEADERS frame whose payload never finishes.
            bytes.extend([0, 64, 0, 1, 5, 0, 0, 0, 1, 0x82]);
            bytes
        }
    };
    let mut readers = vec![];
    let mut writers = vec![];
    for _ in 0..64 {
        let mut stream = connection(&server).await?;
        stream.write_all(&payload).await?;
        let (read, write) = tokio::io::split(stream);
        readers.push(read);
        writers.push(write);
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let rejected = timeout(Duration::from_secs(3), fresh_status(&server)).await?;
    assert!(
        !matches!(rejected, Ok(ref response) if response.starts_with("HTTP/1.1 200")),
        "The connection cap was not reached"
    );

    // Keep every client's write half alive until the server has recovered.
    // Trickle bytes must not extend header/protocol deadlines.
    let dripping = tokio::spawn(async move {
        let mut prefix_index = 1;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let byte = match stall {
                Stall::HeaderDrip => Some(b'x'),
                Stall::PrefaceDrip => {
                    let byte = PREFACE.get(prefix_index).copied();
                    prefix_index += 1;
                    byte
                }
                Stall::Http2FrameDrip => Some(0),
                Stall::Silent | Stall::Headers => None,
            };
            if let Some(byte) = byte {
                for writer in &mut writers {
                    // Retain even failed sockets; only the server closes this connection.
                    let _ = writer.write_all(&[byte]).await;
                }
            }
        }
    });
    let deadline = if matches!(stall, Stall::Http2FrameDrip) {
        24
    } else {
        14
    };
    let closed = timeout(
        Duration::from_secs(deadline),
        join_all(readers.iter_mut().map(|reader| async move {
            let mut response = vec![];
            reader.read_to_end(&mut response).await
        })),
    )
    .await;
    if closed.is_err() {
        dripping.abort();
    }
    let closed = closed?;
    for result in closed {
        if let Err(error) = result {
            assert!(
                matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset
                        | io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::BrokenPipe
                ),
                "{error}"
            );
        }
    }
    assert!(
        started.elapsed() >= Duration::from_secs(9),
        "An unrelated early rejection closed the sockets"
    );
    // All attacker read/write halves are still owned here; no client-side cleanup
    // may be responsible for the recovered slot.
    let recovered = timeout(Duration::from_secs(3), fresh_status(&server)).await;
    dripping.abort();
    assert!(recovered??.starts_with("HTTP/1.1 200"));
    Ok(())
}

#[tokio::test]
async fn silent_connections_release_slots_for_http_and_https() -> Result {
    for https in [false, true] {
        stalled_connections_expire(Stall::Silent, https).await?;
    }
    Ok(())
}

#[tokio::test]
async fn incomplete_headers_release_slots_for_http_and_https() -> Result {
    for https in [false, true] {
        stalled_connections_expire(Stall::Headers, https).await?;
    }
    Ok(())
}

#[tokio::test]
async fn slow_headers_have_an_absolute_deadline_for_http_and_https() -> Result {
    for https in [false, true] {
        stalled_connections_expire(Stall::HeaderDrip, https).await?;
    }
    Ok(())
}

#[tokio::test]
async fn slow_protocol_prefaces_have_an_absolute_deadline_for_http_and_https() -> Result {
    for https in [false, true] {
        stalled_connections_expire(Stall::PrefaceDrip, https).await?;
    }
    Ok(())
}

#[tokio::test]
async fn slow_http2_frames_cannot_hold_slots_for_http_and_https() -> Result {
    for https in [false, true] {
        stalled_connections_expire(Stall::Http2FrameDrip, https).await?;
    }
    Ok(())
}

async fn read_frame(
    stream: &mut (impl AsyncRead + Unpin + ?Sized),
) -> Result<(u8, u8, u32, Vec<u8>)> {
    let mut header = [0; 9];
    stream.read_exact(&mut header).await?;
    let length = u32::from_be_bytes([0, header[0], header[1], header[2]]) as usize;
    assert!(length <= 65536);
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload).await?;
    Ok((
        header[3],
        header[4],
        u32::from_be_bytes(header[5..].try_into()?),
        payload,
    ))
}

#[tokio::test]
async fn healthy_http2_connection_answers_pings_and_remains_reusable() -> Result {
    for https in [false, true] {
        let mut server = Server::new()?;
        let tls = Tls::new("127.0.0.1", false)?;
        if https {
            tls.configure(&mut server);
        }
        server.start().await?;
        let mut stream = connection(&server).await?;
        stream.write_all(PREFACE).await?;
        stream.write_all(&frame(4, 0, 0, &[])).await?;
        let mut pings = 0;
        while pings < 3 {
            let (kind, flags, _, payload) =
                timeout(Duration::from_secs(15), read_frame(&mut stream)).await??;
            match (kind, flags) {
                (4, 0) => stream.write_all(&frame(4, 1, 0, &[])).await?,
                (6, 0) => {
                    stream.write_all(&frame(6, 1, 0, &payload)).await?;
                    pings += 1;
                }
                (7, _) => panic!("Healthy HTTP/2 connection received GOAWAY"),
                _ => {}
            }
        }
        // Reuse this exact socket after ~30 seconds; reconnecting would hide a bug.
        let authority = format!("localhost:{}", server.port);
        let mut headers = vec![0x82, if https { 0x87 } else { 0x86 }, 0x04, 11];
        headers.extend(b"/api/status");
        headers.extend([0x01, authority.len() as u8]);
        headers.extend(authority.as_bytes());
        stream.write_all(&frame(1, 5, 1, &headers)).await?;
        let body = timeout(Duration::from_secs(3), async {
            let mut body = vec![];
            loop {
                let (kind, flags, id, payload) = read_frame(&mut stream).await?;
                assert_ne!(kind, 7, "Healthy connection received GOAWAY");
                if kind == 0 && id == 1 {
                    body.extend(payload);
                }
                if id == 1 && matches!(kind, 0 | 1) && flags & 1 != 0 {
                    return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(body);
                }
            }
        })
        .await??;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body)?["setup_required"],
            true
        );
    }
    Ok(())
}

#[tokio::test]
async fn healthy_http1_connection_stays_open_across_requests() -> Result {
    let mut server = Server::new()?;
    server.start().await?;
    let mut stream = BufReader::new(connection(&server).await?);
    for attempt in 0..8 {
        if attempt != 0 {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        stream
            .write_all(
                format!(
                    "GET /api/status HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
                    server.port
                )
                .as_bytes(),
            )
            .await?;
        let mut line = String::new();
        stream.read_line(&mut line).await?;
        assert!(line.starts_with("HTTP/1.1 200"));
        let mut length = None;
        loop {
            line.clear();
            stream.read_line(&mut line).await?;
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = Some(value.trim().parse::<usize>()?);
            }
        }
        let mut body = vec![0; length.ok_or("Missing response length")?];
        stream.read_exact(&mut body).await?;
    }
    Ok(())
}
