use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use reqwest::{RequestBuilder, Response};
use serde_json::Value;
use url::{Host, Url};

use crate::engine::{EngineClass, TextSink};
use crate::error::{Error, Result};

pub(crate) fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .use_preconfigured_tls(lazymail_accounts::tls_config())
        // A redirect would send the request, mail included, to an address nobody checked, and a
        // proxy named in the environment would take a loopback request off the computer.
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        // A stream may run long; what must not happen is silence.
        .read_timeout(Duration::from_secs(120))
        .build()
        .expect("http client")
}

/// A base address that has passed the plain-http rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    base: String,
}

/// What may appear in an error: no user name, password, path or query, which can hold a key.
fn shown(address: &str) -> String {
    match Url::parse(address) {
        Ok(url) => match (url.host_str(), url.port()) {
            (Some(host), Some(port)) => format!("{}://{host}:{port}", url.scheme()),
            (Some(host), None) => format!("{}://{host}", url.scheme()),
            _ => "the address".to_string(),
        },
        Err(_) => "the address".to_string(),
    }
}

fn parse(address: &str) -> Result<Url> {
    let url = Url::parse(address).map_err(|_| Error::BadAddress(shown(address)))?;
    let plain = url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() || !plain {
        return Err(Error::BadAddress(shown(address)));
    }
    Ok(url)
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip == Ipv4Addr::LOCALHOST,
        Some(Host::Ipv6(ip)) => ip == Ipv6Addr::LOCALHOST,
        _ => false,
    }
}

impl Endpoint {
    /// 127.0.0.1 or ::1 only, over http or https.
    pub fn local(address: &str) -> Result<Endpoint> {
        let url = parse(address)?;
        if !is_loopback(&url) {
            return Err(Error::NotLocal(shown(address)));
        }
        Ok(Endpoint::from_url(url))
    }

    /// Anything else needs https, unless the person confirmed this network address.
    pub fn cloud(address: &str, confirmed_plain_http: bool) -> Result<Endpoint> {
        let url = parse(address)?;
        if url.scheme() != "https" && !confirmed_plain_http {
            return Err(Error::Insecure(shown(address)));
        }
        Ok(Endpoint::from_url(url))
    }

    /// Picks the class from the address, for an OpenAI-style server the person typed in.
    pub fn classify(address: &str, confirmed_plain_http: bool) -> Result<(Endpoint, EngineClass)> {
        if is_loopback(&parse(address)?) {
            Ok((Endpoint::local(address)?, EngineClass::Local))
        } else {
            Ok((
                Endpoint::cloud(address, confirmed_plain_http)?,
                EngineClass::Cloud,
            ))
        }
    }

    fn from_url(url: Url) -> Endpoint {
        Endpoint {
            base: url.as_str().trim_end_matches('/').to_string(),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }
}

pub(crate) async fn send(request: RequestBuilder) -> Result<Response> {
    let response = request
        .send()
        .await
        .map_err(|e| Error::EngineDown(e.without_url().to_string()))?;
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    Err(status_error(status, &body))
}

pub(crate) fn status_error(status: u16, body: &str) -> Error {
    let message = error_message(body);
    match status {
        401 | 403 => Error::BadKey,
        429 => Error::RateLimited,
        500..=599 => Error::EngineDown(format!("status {status}: {message}")),
        _ => Error::Api { status, message },
    }
}

fn error_message(body: &str) -> String {
    let from_json = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        let e = v.get("error")?;
        e.get("message")
            .or(Some(e))
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    let text = from_json.unwrap_or_else(|| body.trim().to_string());
    text.chars().take(300).collect()
}

pub(crate) fn json_error(e: reqwest::Error) -> Error {
    Error::BadResponse(e.without_url().to_string())
}

/// Server-sent events: the `data:` payloads, one per event.
#[derive(Default)]
pub(crate) struct Sse {
    buf: Vec<u8>,
}

impl Sse {
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some((end, skip)) = event_end(&self.buf) {
            let raw: Vec<u8> = self.buf.drain(..end + skip).take(end).collect();
            let text = String::from_utf8_lossy(&raw);
            let data: Vec<&str> = text
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(|d| d.strip_prefix(' ').unwrap_or(d))
                .collect();
            if !data.is_empty() {
                out.push(data.join("\n"));
            }
        }
        out
    }
}

fn event_end(buf: &[u8]) -> Option<(usize, usize)> {
    (0..buf.len()).find_map(|i| {
        if buf[i..].starts_with(b"\r\n\r\n") {
            Some((i, 4))
        } else if buf[i..].starts_with(b"\n\n") {
            Some((i, 2))
        } else {
            None
        }
    })
}

/// Reads a streamed response, handing each data payload to `on_data`.
pub(crate) async fn read_sse(
    mut response: Response,
    mut on_data: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let mut sse = Sse::default();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| Error::EngineDown(e.without_url().to_string()))?
    {
        for data in sse.push(&chunk) {
            on_data(&data)?;
        }
    }
    Ok(())
}

pub(crate) fn emit(sink: &mut Option<TextSink<'_>>, text: &str) {
    if let Some(sink) = sink {
        sink(text);
    }
}

/// An address nothing listens on.
#[cfg(test)]
pub(crate) fn dead_address() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_means_127_0_0_1_or_ipv6_loopback() {
        assert!(Endpoint::local("http://127.0.0.1:11434/v1").is_ok());
        assert!(Endpoint::local("http://[::1]:1234/v1").is_ok());
        for other in [
            "http://localhost:1234",
            "http://192.168.1.5:1234",
            "https://api.example.com",
        ] {
            assert!(
                matches!(Endpoint::local(other), Err(Error::NotLocal(_))),
                "{other}"
            );
        }
    }

    #[test]
    fn other_addresses_need_https_unless_confirmed() {
        assert!(Endpoint::cloud("https://example.com/v1", false).is_ok());
        assert!(matches!(
            Endpoint::cloud("http://192.168.1.5:8080/v1", false),
            Err(Error::Insecure(_))
        ));
        assert!(matches!(
            Endpoint::cloud("http://127.0.0.1:8080/v1", false),
            Err(Error::Insecure(_))
        ));
        assert!(Endpoint::cloud("http://192.168.1.5:8080/v1", true).is_ok());
        assert!(matches!(
            Endpoint::cloud("ftp://x", true),
            Err(Error::BadAddress(_))
        ));
        assert!(matches!(
            Endpoint::cloud("nonsense", true),
            Err(Error::BadAddress(_))
        ));
    }

    #[test]
    fn classify_picks_the_class_from_the_address() {
        let (_, c) = Endpoint::classify("http://127.0.0.1:8080/v1", false).unwrap();
        assert_eq!(c, EngineClass::Local);
        let (_, c) = Endpoint::classify("https://example.com/v1", false).unwrap();
        assert_eq!(c, EngineClass::Cloud);
        assert!(Endpoint::classify("http://10.0.0.2/v1", false).is_err());
    }

    #[test]
    fn urls_join_without_double_slashes() {
        let e = Endpoint::local("http://127.0.0.1:1234/v1/").unwrap();
        assert_eq!(e.url("/models"), "http://127.0.0.1:1234/v1/models");
    }

    #[test]
    fn sse_events_split_across_chunks_and_multibyte_characters() {
        let mut sse = Sse::default();
        let bytes = "data: {\"t\":\"é\"}\n\ndata: second\r\n\r\n".as_bytes();
        let mut got = Vec::new();
        for part in bytes.chunks(3) {
            got.extend(sse.push(part));
        }
        assert_eq!(got, vec!["{\"t\":\"é\"}".to_string(), "second".to_string()]);
    }

    #[test]
    fn sse_ignores_event_names_and_comments() {
        let mut sse = Sse::default();
        let got = sse.push(b": ping\n\nevent: x\ndata: a\n\n");
        assert_eq!(got, vec!["a".to_string()]);
    }

    #[test]
    fn status_codes_map_to_typed_errors() {
        assert_eq!(status_error(401, ""), Error::BadKey);
        assert_eq!(status_error(429, ""), Error::RateLimited);
        assert!(matches!(status_error(503, "busy"), Error::EngineDown(_)));
        assert_eq!(
            status_error(400, r#"{"error":{"message":"bad field"}}"#),
            Error::Api {
                status: 400,
                message: "bad field".into()
            }
        );
    }

    #[test]
    fn a_key_in_the_address_is_refused_and_never_shown() {
        for address in [
            "https://user:sk-secret@example.com/v1",
            "https://example.com/v1?key=sk-secret",
        ] {
            let err = Endpoint::cloud(address, false).unwrap_err();
            assert!(matches!(err, Error::BadAddress(_)));
            assert!(!err.to_string().contains("sk-secret"), "{err}");
        }
        let err = Endpoint::cloud("http://u:sk-secret@10.0.0.2/v1", false).unwrap_err();
        assert!(!err.to_string().contains("sk-secret"));
    }

    #[tokio::test]
    async fn a_redirect_is_an_error_and_is_not_followed() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let target = MockServer::start().await;
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(307).insert_header("location", target.uri().as_str()),
            )
            .mount(&server)
            .await;
        let err = send(client().post(server.uri()).body("MAILTEXT"))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Api { status: 307, .. }), "{err:?}");
        assert!(target.received_requests().await.unwrap().is_empty());
    }
}
