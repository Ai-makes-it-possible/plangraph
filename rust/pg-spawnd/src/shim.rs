//! `pg-spawnd shim`: bridge stdin/stdout to the local MCP server socket.
//!
//! Ordinary traffic is forwarded to the local daemon. A shim launched with a
//! private result broker resolves scoped review calls on that channel.

use std::collections::VecDeque;
use std::future::Future;
use std::io::{Read, Write};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

#[cfg(unix)]
#[path = "shim_checked_result.rs"]
mod checked_result;

const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// PG_SPAWND_SHIM_FLUSH_MS exists for tests only; production defaults to 5000 ms.
fn flush_deadline() -> std::time::Duration {
    std::time::Duration::from_millis(
        std::env::var("PG_SPAWND_SHIM_FLUSH_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|ms| (50..=60000).contains(ms))
            .unwrap_or(5000),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn connect_timeout_is_two_seconds() {
        assert_eq!(super::CONNECT_TIMEOUT, std::time::Duration::from_secs(2));
    }

    #[tokio::test(start_paused = true)]
    async fn pending_connect_expires_within_one_timeout() {
        use std::time::Duration;

        let start = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_millis(2500),
            super::connect_with_timeout(std::future::pending::<Result<(), String>>(), None),
        )
        .await
        .expect("pending connect must complete within one timeout");
        assert_eq!(result.unwrap_err(), "timed out connecting to pg-spawnd");
        assert!(start.elapsed() >= Duration::from_secs(2));
    }

    /// Long daemon replies stream without a size limit and private replies stay between lines.
    #[tokio::test]
    async fn checked_shim_streams_large_daemon_replies() {
        use super::*;
        let (mut daemon, mut socket) = tokio::io::duplex(8192);
        let (mut stdout, mut client) = tokio::io::duplex(8192);
        let (send, mut replies) = tokio::sync::mpsc::channel(1);
        let relay = tokio::spawn(async move {
            copy_replies(&mut socket, &mut stdout, &mut replies)
                .await
                .unwrap();
        });
        daemon.write_all(b"x").await.unwrap();
        let mut first = [0];
        client.read_exact(&mut first).await.unwrap();
        assert_eq!(first, [b'x']);
        send.send(b"private\n".to_vec()).await.unwrap();
        // Wait for the relay to take the reply while the daemon line is still open.
        drop(send.reserve().await.unwrap());
        drop(send);
        let size = 17 * 1024 * 1024;
        let producer = tokio::spawn(async move {
            daemon.write_all(&vec![b'x'; size]).await.unwrap();
            daemon.write_all(b"\ntrailing daemon line\n").await.unwrap();
        });
        let mut bytes = Vec::new();
        client.read_to_end(&mut bytes).await.unwrap();
        producer.await.unwrap();
        relay.await.unwrap();
        assert!(bytes[..size].iter().all(|byte| *byte == b'x'));
        assert_eq!(&bytes[size..], b"\nprivate\ntrailing daemon line\n");
    }

    /// A truncated daemon line cannot silently swallow a completed checked reply.
    #[tokio::test]
    async fn checked_shim_rejects_truncated_daemon_reply_with_pending_result() {
        use super::*;
        let (mut daemon, mut socket) = tokio::io::duplex(64);
        let (mut stdout, mut client) = tokio::io::duplex(64);
        let (send, mut replies) = tokio::sync::mpsc::channel(1);
        let relay =
            tokio::spawn(async move { copy_replies(&mut socket, &mut stdout, &mut replies).await });
        daemon.write_all(b"x").await.unwrap();
        let mut first = [0];
        client.read_exact(&mut first).await.unwrap();
        send.send(b"private\n".to_vec()).await.unwrap();
        drop(send.reserve().await.unwrap());
        drop(daemon);
        assert_eq!(
            relay.await.unwrap().unwrap_err().kind(),
            std::io::ErrorKind::UnexpectedEof
        );
    }
}

async fn connect_with_deadline<T>(
    connect: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let override_ms = std::env::var("PG_SPAWND_CONNECT_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok());
    connect_with_timeout(connect, override_ms).await
}

/// Apply the selected deadline to one connection attempt.
async fn connect_with_timeout<T>(
    connect: impl Future<Output = Result<T, String>>,
    override_ms: Option<u64>,
) -> Result<T, String> {
    let deadline = override_ms
        .filter(|ms| *ms != u64::MAX)
        .map(std::time::Duration::from_millis)
        .unwrap_or(CONNECT_TIMEOUT);
    tokio::time::timeout(deadline, async {
        if override_ms == Some(u64::MAX) {
            // Explicit diagnostic hook exercises a connect that never completes.
            std::future::pending::<()>().await;
        }
        connect.await
    })
    .await
    .map_err(|_| "timed out connecting to pg-spawnd".to_string())?
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|e| e.to_string())
}

#[cfg(unix)]
pub(crate) fn run(socket: Option<String>) -> Result<(), String> {
    let path = crate::transport_unix::resolve_socket_path(socket.as_deref())?;
    let runtime = runtime()?;
    let result = runtime.block_on(async {
        let stream = connect_with_deadline(crate::transport_unix::connect(&path)).await?;
        bridge(stream, pg_worker_core::review_split::has_result_handle()).await
    });
    // A stalled stdout writer must not extend the bounded EOF drain forever.
    runtime.shutdown_timeout(std::time::Duration::ZERO);
    result
}

#[cfg(windows)]
pub(crate) fn run(socket: Option<String>) -> Result<(), String> {
    if socket.is_some() {
        return Err("--socket is unsupported; use the per-user pg-spawnd pipe".into());
    }
    let runtime = runtime()?;
    let result = runtime.block_on(async {
        let stream = connect_with_deadline(crate::transport_windows::connect()).await?;
        bridge(stream, false).await
    });
    runtime.shutdown_timeout(std::time::Duration::ZERO);
    result
}

/// Copy both ways and drain output for a bounded interval after stdin closes.
async fn bridge<S>(stream: S, checked: bool) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut socket_read, mut socket_write) = tokio::io::split(stream);
    let (sender, mut replies) = tokio::sync::mpsc::channel(1);
    let input = async {
        let mut stdin = BlockingStdin::default();
        #[cfg(unix)]
        let result = if checked {
            checked_result::requests(stdin, &mut socket_write, sender).await
        } else {
            tokio::io::copy(&mut stdin, &mut socket_write)
                .await
                .map(|_| ())
        };
        #[cfg(not(unix))]
        let result = {
            drop(sender);
            tokio::io::copy(&mut stdin, &mut socket_write)
                .await
                .map(|_| ())
        };
        result.map_err(|e| format!("stdin copy failed: {e}"))?;
        socket_write.shutdown().await.map_err(|e| e.to_string())
    };
    let output = async {
        let mut stdout = BlockingStdout::default();
        if checked {
            copy_replies(&mut socket_read, &mut stdout, &mut replies).await
        } else {
            tokio::io::copy(&mut socket_read, &mut stdout)
                .await
                .map(|_| ())
        }
        .map_err(|e| format!("socket copy failed: {e}"))?;
        stdout.flush().await.map_err(|e| e.to_string())
    };
    tokio::pin!(output);
    tokio::select! {
        result = input => {
            result?;
            tokio::time::timeout(flush_deadline(), &mut output).await.unwrap_or(Ok(()))
        }
        result = &mut output => result
    }
}

/// Stream daemon replies of any size and inject private replies only between messages.
async fn copy_replies(
    socket: &mut (impl AsyncRead + Unpin),
    stdout: &mut (impl AsyncWrite + Unpin),
    replies: &mut tokio::sync::mpsc::Receiver<Vec<u8>>,
) -> std::io::Result<()> {
    let mut buffer = [0; 8192];
    let mut boundary = true;
    let mut pending: Option<Vec<u8>> = None;
    let mut receiving = true;
    loop {
        tokio::select! {
            count = socket.read(&mut buffer) => {
                let count = count?;
                if count == 0 {
                    // A queued reply can arrive concurrently with an ordinary daemon close.
                    if !boundary {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "daemon closed during an MCP reply",
                        ));
                    }
                    while let Ok(reply) = replies.try_recv() {
                        stdout.write_all(&reply).await?;
                    }
                    return Ok(());
                }
                let chunk = &buffer[..count];
                if let Some(offset) = pending.as_ref().and_then(|_| chunk.iter().position(|byte| *byte == b'\n')) {
                    stdout.write_all(&chunk[..=offset]).await?;
                    if let Some(reply) = pending.take() {
                        stdout.write_all(&reply).await?;
                    }
                    stdout.write_all(&chunk[offset + 1..]).await?;
                } else {
                    stdout.write_all(chunk).await?;
                }
                boundary = chunk.last() == Some(&b'\n');
            }
            reply = replies.recv(), if receiving && pending.is_none() => {
                match reply {
                    Some(bytes) if boundary => stdout.write_all(&bytes).await?,
                    Some(bytes) => pending = Some(bytes),
                    None => receiving = false,
                }
            }
        }
    }
}

/// `AsyncRead` over stdin: each fill runs a blocking read on the pool.
#[derive(Default)]
struct BlockingStdin {
    pending: Option<tokio::task::JoinHandle<std::io::Result<Vec<u8>>>>,
    leftover: VecDeque<u8>,
}

impl AsyncRead for BlockingStdin {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        let take = this.leftover.len().min(buf.remaining());
        if take > 0 {
            let chunk: Vec<u8> = this.leftover.drain(..take).collect();
            buf.put_slice(&chunk);
            return Poll::Ready(Ok(()));
        }
        if this.pending.is_none() {
            this.pending = Some(tokio::task::spawn_blocking(|| {
                let mut chunk = vec![0u8; 8192];
                let read = Read::read(&mut std::io::stdin(), &mut chunk)?;
                chunk.truncate(read);
                Ok(chunk)
            }));
        }
        match Pin::new(this.pending.as_mut().expect("pending read")).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(result) => {
                this.pending = None;
                let chunk = match result {
                    Err(join) => return Poll::Ready(Err(std::io::Error::other(join))),
                    Ok(Err(err)) => return Poll::Ready(Err(err)),
                    Ok(Ok(chunk)) => chunk,
                };
                let take = chunk.len().min(buf.remaining());
                buf.put_slice(&chunk[..take]);
                this.leftover.extend(&chunk[take..]);
                Poll::Ready(Ok(()))
            }
        }
    }
}

/// `AsyncWrite` over stdout: one blocking write is in flight at a time.
#[derive(Default)]
struct BlockingStdout {
    pending: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
}

impl BlockingStdout {
    fn poll_write_done(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.pending.as_mut() {
            None => Poll::Ready(Ok(())),
            Some(handle) => match Pin::new(handle).poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(result) => {
                    self.pending = None;
                    match result {
                        Err(join) => Poll::Ready(Err(std::io::Error::other(join))),
                        Ok(inner) => Poll::Ready(inner),
                    }
                }
            },
        }
    }
}

impl AsyncWrite for BlockingStdout {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = &mut *self;
        if this.pending.is_none() {
            let data = buf.to_vec();
            this.pending = Some(tokio::task::spawn_blocking(move || {
                // std's stdout is line-buffered: flush, or the bytes after the
                // last newline would sit in the buffer until the next write.
                let mut out = std::io::stdout().lock();
                Write::write_all(&mut out, &data)?;
                Write::flush(&mut out)
            }));
        }
        match this.poll_write_done(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(err)) => Poll::Ready(Err(err)),
            Poll::Ready(Ok(())) => Poll::Ready(Ok(buf.len())),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.get_mut().poll_write_done(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.get_mut().poll_write_done(cx)
    }
}
