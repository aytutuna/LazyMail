use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::{client::TlsStream, TlsConnector};

use crate::error::{Error, Result};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// A server that answers a certificate probe slowly or at length is not worth waiting for.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_LINE_MAX: usize = 4096;

#[derive(Debug)]
pub(crate) enum Stream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

pub(crate) async fn tcp(host: &str, port: u16) -> Result<TcpStream> {
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| Error::Io(io::ErrorKind::TimedOut.into()))??;
    tcp.set_nodelay(true)?;
    // A connection that dies silently (a network change, a NAT that forgot it) is noticed
    // by the system instead of being waited on.
    let keepalive = TcpKeepalive::new()
        .with_time(Duration::from_secs(60))
        .with_interval(Duration::from_secs(20));
    SockRef::from(&tcp).set_tcp_keepalive(&keepalive)?;
    Ok(tcp)
}

pub(crate) async fn upgrade(
    tcp: TcpStream,
    host: &str,
    config: &Arc<ClientConfig>,
) -> Result<Stream> {
    let name = ServerName::try_from(host.to_string())
        .map_err(|_| Error::Protocol(format!("{host} is not a valid server name")))?;
    let tls = TlsConnector::from(config.clone())
        .connect(name, tcp)
        .await?;
    Ok(Stream::Tls(Box::new(tls)))
}

/// Connects the way an IMAP session would, up to the TLS handshake, and stops there. Meant for a
/// config that records the certificate it is shown.
pub(crate) async fn handshake(
    host: &str,
    port: u16,
    transport: crate::Transport,
    config: &Arc<ClientConfig>,
) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut tcp = tcp(host, port).await?;
    tokio::time::timeout(PROBE_TIMEOUT, async {
        match transport {
            crate::Transport::Plain => {
                return Err(Error::Protocol(
                    "there is no certificate without TLS".into(),
                ))
            }
            crate::Transport::Tls => {}
            crate::Transport::StartTls => {
                // Replies are read a byte at a time so nothing of the TLS handshake is taken.
                async fn line(tcp: &mut TcpStream) -> Result<String> {
                    let mut out = Vec::new();
                    loop {
                        let b = tcp.read_u8().await?;
                        if b == b'\n' {
                            return Ok(String::from_utf8_lossy(&out).into_owned());
                        }
                        out.push(b);
                        if out.len() > PROBE_LINE_MAX {
                            return Err(Error::Protocol("the server's reply is too long".into()));
                        }
                    }
                }
                line(&mut tcp).await?;
                tcp.write_all(b"cert STARTTLS\r\n").await?;
                loop {
                    let reply = line(&mut tcp).await?;
                    if let Some(rest) = reply.strip_prefix("cert ") {
                        if rest.starts_with("OK") {
                            break;
                        }
                        return Err(Error::Refused(rest.trim().to_string()));
                    }
                }
            }
        }
        upgrade(tcp, host, config).await.map(drop)
    })
    .await
    .map_err(|_| Error::Io(io::ErrorKind::TimedOut.into()))?
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Stream::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Stream::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Stream::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Stream::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Stream::Plain(s) => Pin::new(s).poll_flush(cx),
            Stream::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Stream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Stream::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}
