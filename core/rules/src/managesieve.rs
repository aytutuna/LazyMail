//! A ManageSieve client (RFC 5804), as far as Alazy's rules need it.

use std::sync::Arc;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::error::{Error, Result};

const TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// A script or listing larger than this is not read.
const MAX_LITERAL: usize = 1 << 20;
const MAX_LINE: usize = 8192;

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// The usual way: the password goes only after STARTTLS has succeeded.
    StartTls,
    /// No encryption, for the test servers on this machine.
    Plain,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub implementation: String,
    /// The Sieve extensions the server supports.
    pub sieve: Vec<String>,
    pub sasl: Vec<String>,
    pub starttls: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    pub name: String,
    pub active: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Status {
    Ok,
    No,
    Bye,
}

struct Reply {
    status: Status,
    /// What the server said after the status, such as the reason for a refusal.
    message: String,
    lines: Vec<Vec<String>>,
}

/// A word of a reply. Only an atom can be a status: a script may be called "OK".
struct Tok {
    text: String,
    atom: bool,
}

fn str_tok(text: String) -> Tok {
    Tok { text, atom: false }
}

pub struct ManageSieve {
    io: BufReader<Box<dyn Io>>,
    caps: Capabilities,
}

/// ManageSieve's own port, the one providers that offer it listen on.
pub const PORT: u16 = 4190;

impl ManageSieve {
    /// Whether a server offers ManageSieve: the capabilities in its greeting, which it sends
    /// before any sign-in, or None when nothing answers like one. Nothing is sent.
    pub async fn probe(host: &str, port: u16) -> Option<Capabilities> {
        let ask = async {
            let tcp = TcpStream::connect((host, port)).await.ok()?;
            let mut r = BufReader::new(tcp);
            // The greeting opens with a quoted capability name; another protocol does not.
            if r.fill_buf().await.ok()?.first() != Some(&b'"') {
                return None;
            }
            expect_ok(read_reply(&mut r).await.ok()?).ok()
        };
        let reply = tokio::time::timeout(PROBE_TIMEOUT, ask).await.ok()??;
        let caps = capabilities(&reply);
        (!caps.sieve.is_empty()).then_some(caps)
    }

    /// Connects and signs in with PLAIN, the way app passwords work.
    pub async fn connect(
        host: &str,
        port: u16,
        transport: Transport,
        tls: &Arc<ClientConfig>,
        user: &str,
        password: &str,
    ) -> Result<ManageSieve> {
        let tcp = timed(TcpStream::connect((host, port))).await?;
        tcp.set_nodelay(true)?;
        let mut r = BufReader::new(tcp);
        let mut caps = capabilities(&expect_ok(read_reply(&mut r).await?)?);
        let mut io: BufReader<Box<dyn Io>> = match transport {
            Transport::Plain => BufReader::new(Box::new(r.into_inner())),
            Transport::StartTls => {
                if !caps.starttls {
                    return Err(Error::Sieve("the server does not offer STARTTLS".into()));
                }
                send(r.get_mut(), "STARTTLS\r\n").await?;
                expect_ok(read_reply(&mut r).await?)?;
                let name = ServerName::try_from(host.to_string())
                    .map_err(|_| Error::Sieve(format!("{host} is not a valid server name")))?;
                let tls =
                    timed(TlsConnector::from(tls.clone()).connect(name, r.into_inner())).await?;
                let mut io: BufReader<Box<dyn Io>> = BufReader::new(Box::new(tls));
                // The server lists its capabilities again once the connection is encrypted.
                caps = capabilities(&expect_ok(read_reply(&mut io).await?)?);
                io
            }
        };
        let plain = STANDARD.encode(format!("\0{user}\0{password}"));
        send(
            io.get_mut(),
            &format!("AUTHENTICATE \"PLAIN\" \"{plain}\"\r\n"),
        )
        .await?;
        let reply = read_reply(&mut io).await?;
        if reply.status != Status::Ok {
            return Err(Error::Sieve(format!(
                "the server refused the sign-in: {}",
                reply.message
            )));
        }
        Ok(ManageSieve { io, caps })
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.caps
    }

    pub async fn list(&mut self) -> Result<Vec<Script>> {
        let reply = self.command("LISTSCRIPTS\r\n").await?;
        Ok(reply
            .lines
            .iter()
            .filter_map(|l| {
                Some(Script {
                    name: l.first()?.clone(),
                    active: l.get(1).is_some_and(|a| a.eq_ignore_ascii_case("ACTIVE")),
                })
            })
            .collect())
    }

    pub async fn get(&mut self, name: &str) -> Result<String> {
        let reply = self
            .command(&format!("GETSCRIPT {}\r\n", quote(name)?))
            .await?;
        reply
            .lines
            .into_iter()
            .next()
            .and_then(|l| l.into_iter().next())
            .ok_or_else(|| Error::Sieve("the server sent no script".into()))
    }

    /// Asks the server to compile a script without storing it.
    pub async fn check(&mut self, script: &str) -> Result<()> {
        self.command(&format!("CHECKSCRIPT {}\r\n", literal(script)))
            .await
            .map(drop)
    }

    pub async fn put(&mut self, name: &str, script: &str) -> Result<()> {
        self.command(&format!(
            "PUTSCRIPT {} {}\r\n",
            quote(name)?,
            literal(script)
        ))
        .await
        .map(drop)
    }

    /// Makes a script the active one; the empty name switches filtering off.
    pub async fn set_active(&mut self, name: &str) -> Result<()> {
        self.command(&format!("SETACTIVE {}\r\n", quote(name)?))
            .await
            .map(drop)
    }

    pub async fn delete(&mut self, name: &str) -> Result<()> {
        self.command(&format!("DELETESCRIPT {}\r\n", quote(name)?))
            .await
            .map(drop)
    }

    pub async fn logout(mut self) {
        let _ = send(self.io.get_mut(), "LOGOUT\r\n").await;
    }

    async fn command(&mut self, line: &str) -> Result<Reply> {
        send(self.io.get_mut(), line).await?;
        expect_ok(read_reply(&mut self.io).await?)
    }
}

async fn timed<T, E: Into<Error>>(
    f: impl std::future::Future<Output = std::result::Result<T, E>>,
) -> Result<T> {
    match tokio::time::timeout(TIMEOUT, f).await {
        Ok(r) => r.map_err(Into::into),
        Err(_) => Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
    }
}

async fn send<W: AsyncWrite + Unpin + ?Sized>(out: &mut W, line: &str) -> Result<()> {
    timed(out.write_all(line.as_bytes())).await?;
    timed(out.flush()).await
}

fn expect_ok(reply: Reply) -> Result<Reply> {
    match reply.status {
        Status::Ok => Ok(reply),
        Status::No => Err(Error::Sieve(reply.message)),
        Status::Bye => Err(Error::Sieve(format!(
            "the server closed the connection: {}",
            reply.message
        ))),
    }
}

fn quote(s: &str) -> Result<String> {
    if s.chars().any(char::is_control) {
        return Err(Error::Sieve("a name contains a control character".into()));
    }
    Ok(format!(
        "\"{}\"",
        s.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// A non-synchronizing literal, so a script goes out in one write.
fn literal(s: &str) -> String {
    format!("{{{}+}}\r\n{s}", s.len())
}

fn capabilities(reply: &Reply) -> Capabilities {
    let mut caps = Capabilities::default();
    for line in &reply.lines {
        let words = |v: Option<&String>| -> Vec<String> {
            v.map(|s| s.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default()
        };
        match line.first().map(|k| k.to_ascii_uppercase()).as_deref() {
            Some("IMPLEMENTATION") => {
                caps.implementation = line.get(1).cloned().unwrap_or_default()
            }
            Some("SIEVE") => caps.sieve = words(line.get(1)),
            Some("SASL") => caps.sasl = words(line.get(1)),
            Some("STARTTLS") => caps.starttls = true,
            _ => {}
        }
    }
    caps
}

/// Reads lines up to and including the one that starts with OK, NO or BYE.
async fn read_reply<R: AsyncBufRead + Unpin>(r: &mut R) -> Result<Reply> {
    let mut lines = Vec::new();
    loop {
        let tokens = timed(read_tokens(r)).await?;
        let Some(first) = tokens.first() else {
            continue;
        };
        let status = match (first.atom, first.text.to_ascii_uppercase().as_str()) {
            (true, "OK") => Some(Status::Ok),
            (true, "NO") => Some(Status::No),
            (true, "BYE") => Some(Status::Bye),
            _ => None,
        };
        if let Some(status) = status {
            // The text is the last word, a string; a "(CODE)" before it is not text.
            let message = tokens
                .iter()
                .skip(1)
                .rfind(|t| !t.atom)
                .map(|t| t.text.clone())
                .unwrap_or_default();
            return Ok(Reply {
                status,
                message,
                lines,
            });
        }
        lines.push(tokens.into_iter().map(|t| t.text).collect());
    }
}

/// One logical line as words: quoted strings and literals come out without their quoting, and
/// a response code in parentheses stays in one piece.
async fn read_tokens<R: AsyncBufRead + Unpin>(r: &mut R) -> std::io::Result<Vec<Tok>> {
    let mut out = Vec::new();
    loop {
        let mut line = Vec::new();
        let n = r.take(MAX_LINE as u64).read_until(b'\n', &mut line).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if !line.ends_with(b"\n") {
            return Err(invalid("a line of the reply is too long"));
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\r', '\n']);
        let mut chars = text.chars().peekable();
        let mut literal_follows = None;
        while let Some(&c) = chars.peek() {
            match c {
                ' ' => {
                    chars.next();
                }
                '"' => {
                    chars.next();
                    let mut s = String::new();
                    loop {
                        match chars.next() {
                            Some('\\') => s.extend(chars.next()),
                            Some('"') => break,
                            Some(c) => s.push(c),
                            None => return Err(invalid("an unfinished string")),
                        }
                    }
                    out.push(str_tok(s));
                }
                '{' => {
                    chars.next();
                    let digits: String =
                        chars.by_ref().take_while(|c| c.is_ascii_digit()).collect();
                    // take_while ate the '+' or '}' that ended the number.
                    let n: usize = digits.parse().map_err(|_| invalid("a bad literal size"))?;
                    if n > MAX_LITERAL {
                        return Err(invalid("a literal is too large"));
                    }
                    literal_follows = Some(n);
                    break;
                }
                '(' => {
                    let mut s = String::new();
                    for c in chars.by_ref() {
                        s.push(c);
                        if c == ')' {
                            break;
                        }
                    }
                    out.push(Tok {
                        text: s,
                        atom: false,
                    });
                }
                _ => {
                    let mut s = String::new();
                    while let Some(&c) = chars.peek() {
                        if c == ' ' {
                            break;
                        }
                        s.push(c);
                        chars.next();
                    }
                    out.push(Tok {
                        text: s,
                        atom: true,
                    });
                }
            }
        }
        match literal_follows {
            Some(n) => {
                let mut data = vec![0; n];
                r.read_exact(&mut data).await?;
                out.push(str_tok(String::from_utf8_lossy(&data).into_owned()));
                // The rest of the line, usually only the line break, is read on the next turn.
            }
            None => return Ok(out),
        }
    }
}

fn invalid(why: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, why.to_string())
}
