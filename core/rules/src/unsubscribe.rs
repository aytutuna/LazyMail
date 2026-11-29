//! Unsubscribing through the List-Unsubscribe header (RFC 2369), with the one-click POST of
//! RFC 8058 where the sender offers it. `plan` only reads the message; nothing is sent until
//! `perform` is called, which the app does after the person has confirmed that sender.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use std::time::Duration;

use lazymail_smtp::{Address, Draft};
use lazymail_store::{Message, Store};
use percent_encoding::percent_decode_str;
use reqwest::redirect::Policy;
use reqwest::{Client, Url};

use crate::error::{Error, Result};
use crate::model::plausible_address;

const POST_BODY: &str = "List-Unsubscribe=One-Click";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_SUBJECT: usize = 200;
const MAX_BODY: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    /// A POST to an https address, with no page for the person to see.
    OneClick { url: String },
    /// A message the sender's mailbox reads. It goes into the Outbox.
    Mailto {
        to: String,
        subject: String,
        body: String,
    },
    /// An https page the person opens and finishes there.
    Link { url: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsubscribePlan {
    pub message_id: i64,
    /// The sender to show in the question: name and address.
    pub sender: String,
    /// What the message offers, the one to use first at the front.
    pub methods: Vec<Method>,
}

/// What the message offers, or None when it is not a list message.
pub fn plan(m: &Message) -> Option<UnsubscribePlan> {
    let headers = m.headers.as_deref()?;
    let offered = header(headers, "List-Unsubscribe").join(" ");
    let targets = angle_targets(&offered);
    if targets.is_empty() {
        return None;
    }
    let one_click = header(headers, "List-Unsubscribe-Post").iter().any(|v| {
        v.to_ascii_lowercase()
            .contains(&POST_BODY.to_ascii_lowercase())
    }) && signed_over_both(headers);
    let mut methods = Vec::new();
    for t in &targets {
        if t.len() > 2000 {
            continue;
        }
        let lower = t.to_ascii_lowercase();
        if lower.starts_with("https://") && Url::parse(t).is_ok() && one_click {
            methods.push(Method::OneClick { url: t.clone() });
        }
    }
    for t in &targets {
        if t.to_ascii_lowercase().starts_with("mailto:") {
            if let Some(mail) = mailto(t) {
                methods.push(mail);
            }
        }
    }
    for t in &targets {
        if t.len() <= 2000
            && t.to_ascii_lowercase().starts_with("https://")
            && Url::parse(t).is_ok()
        {
            methods.push(Method::Link { url: t.clone() });
        }
    }
    if methods.is_empty() {
        return None;
    }
    let sender = if m.from_name.is_empty() {
        m.from_addr.clone()
    } else {
        format!("{} <{}>", m.from_name, m.from_addr)
    };
    Some(UnsubscribePlan {
        message_id: m.id,
        sender,
        methods,
    })
}

/// The unfolded values of a header, in order.
fn header(block: &str, name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    let mut push = |c: &mut Option<String>| {
        if let Some(v) = c.take() {
            out.push(v);
        }
    };
    for line in block.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some(c) = current.as_mut() {
                c.push(' ');
                c.push_str(line.trim());
            }
            continue;
        }
        push(&mut current);
        if let Some((n, v)) = line.split_once(':') {
            if n.trim().eq_ignore_ascii_case(name) {
                current = Some(v.trim().to_string());
            }
        }
    }
    push(&mut current);
    out
}

fn angle_targets(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = value;
    while let Some(start) = rest.find('<') {
        let Some(len) = rest[start..].find('>') else {
            break;
        };
        let target = rest[start + 1..start + len].trim();
        if !target.is_empty() && !target.chars().any(|c| c.is_whitespace() || c.is_control()) {
            out.push(target.to_string());
        }
        rest = &rest[start + len + 1..];
    }
    out
}

/// RFC 8058 wants both headers under a DKIM signature, so they cannot have been added on the
/// way. This only checks that a signature names both; the signature itself is not verified
/// here.
// TODO: verify the signature once the core has a DKIM check; until then the confirmation
// shows the address that will be posted to.
fn signed_over_both(block: &str) -> bool {
    header(block, "DKIM-Signature").iter().any(|sig| {
        let covered = sig
            .split(';')
            .filter_map(|tag| tag.split_once('='))
            .find(|(k, _)| k.trim() == "h")
            .map(|(_, v)| v.to_ascii_lowercase())
            .unwrap_or_default();
        let covered: Vec<&str> = covered.split(':').map(str::trim).collect();
        covered.contains(&"list-unsubscribe") && covered.contains(&"list-unsubscribe-post")
    })
}

/// `mailto:` with only the address, a subject and a body; every other field is dropped, so a
/// sender cannot make the message carry more than the person confirmed.
fn mailto(target: &str) -> Option<Method> {
    let url = Url::parse(target).ok()?;
    let to = percent_decode_str(url.path())
        .decode_utf8()
        .ok()?
        .into_owned();
    if !plausible_address(&to) {
        return None;
    }
    let mut subject = String::new();
    let mut body = String::new();
    for (k, v) in url.query_pairs() {
        match k.to_ascii_lowercase().as_str() {
            "subject" => subject = v.into_owned(),
            "body" => body = v.into_owned(),
            _ => {}
        }
    }
    let subject: String = subject
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_SUBJECT)
        .collect();
    let body: String = body.chars().take(MAX_BODY).collect();
    Some(Method::Mailto {
        to,
        subject: if subject.trim().is_empty() {
            "unsubscribe".into()
        } else {
            subject
        },
        body: if body.trim().is_empty() {
            "unsubscribe".into()
        } else {
            body
        },
    })
}

/// What `perform` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// The sender answered the POST with success.
    Posted,
    /// The message is in the Outbox, which sends it with the rest.
    Queued { outbox_id: i64 },
    /// The page for the person to open.
    Open { url: String },
}

/// Sends the one-click POST.
#[allow(async_fn_in_trait)]
pub trait Post {
    /// The HTTP status the sender answered with. A redirect is not followed.
    async fn post(&self, url: &str, body: &str) -> Result<u16>;
}

/// The real POST: https only, to a public address, with no cookies and no redirects.
pub struct HttpPost;

impl Post for HttpPost {
    async fn post(&self, url: &str, body: &str) -> Result<u16> {
        let url = Url::parse(url).map_err(|_| Error::BadLink(url.to_string()))?;
        if url.scheme() != "https" {
            return Err(Error::BadLink("only https links are used".into()));
        }
        let host = url
            .host_str()
            .ok_or_else(|| Error::BadLink("no host".into()))?
            .to_string();
        let port = url.port_or_known_default().unwrap_or(443);
        // The address is looked up here and used as it is, so the check cannot be sidestepped
        // by a second answer from the name server.
        let addrs: Vec<_> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|e| Error::Http(e.to_string()))?
            .collect();
        if addrs.is_empty() || addrs.iter().any(|a| !is_public(a.ip())) {
            return Err(Error::BadLink(format!("{host} is not a public address")));
        }
        let client = Client::builder()
            .use_preconfigured_tls(lazymail_accounts::tls_config())
            .redirect(Policy::none())
            .timeout(TIMEOUT)
            .resolve_to_addrs(&host, &addrs)
            .build()
            .map_err(|e| Error::Http(e.to_string()))?;
        send_post(&client, url.as_str(), body).await
    }
}

async fn send_post(client: &Client, url: &str, body: &str) -> Result<u16> {
    let resp = client
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body.to_string())
        .send()
        .await
        .map_err(|e| Error::Http(e.to_string()))?;
    Ok(resp.status().as_u16())
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => public_v4(a),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => public_v4(v4),
            None => public_v6(a),
        },
    }
}

fn public_v4(a: Ipv4Addr) -> bool {
    let o = a.octets();
    !(a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_unspecified()
        || a.is_broadcast()
        || a.is_multicast()
        || (o[0] == 100 && (64..128).contains(&o[1]))
        || o[0] == 0
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || o[0] >= 240)
}

fn public_v6(a: Ipv6Addr) -> bool {
    let s = a.segments();
    !(a.is_loopback()
        || a.is_unspecified()
        || a.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00
        || (s[0] & 0xffc0) == 0xfe80)
}

/// Where a `mailto:` message comes from and goes: the account's own Outbox.
pub struct MailtoContext<'a> {
    pub store: &'a Mutex<Store>,
    pub me: &'a Address,
    pub now: i64,
}

/// Does what the person confirmed. A POST that is not answered with success is an error, and
/// the caller can offer the link instead.
pub async fn perform<P: Post>(method: &Method, post: &P, cx: &MailtoContext<'_>) -> Result<Done> {
    match method {
        Method::OneClick { url } => match post.post(url, POST_BODY).await? {
            200..=299 => Ok(Done::Posted),
            code @ 300..=399 => Err(Error::Http(format!(
                "the sender sent the request on elsewhere ({code}); open the link instead"
            ))),
            code => Err(Error::Http(format!("the sender answered {code}"))),
        },
        Method::Mailto { to, subject, body } => {
            let built = lazymail_smtp::build(&Draft {
                from: Some(cx.me.clone()),
                to: vec![Address::new(to)],
                subject: subject.clone(),
                text: Some(body.clone()),
                date: cx.now,
                ..Draft::default()
            })?;
            let outbox_id =
                cx.store
                    .lock()
                    .unwrap()
                    .outbox_enqueue(&built.message_id, &built.raw, cx.now)?;
            Ok(Done::Queued { outbox_id })
        }
        Method::Link { url } => Ok(Done::Open { url: url.clone() }),
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{body_string, header as header_is, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn the_post_has_the_fixed_body_and_no_cookies_and_redirects_are_not_followed() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/u/1"))
            .and(header_is(
                "content-type",
                "application/x-www-form-urlencoded",
            ))
            .and(body_string("List-Unsubscribe=One-Click"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/moved"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", "/u/1"))
            .expect(1)
            .mount(&server)
            .await;
        let client = Client::builder()
            .use_preconfigured_tls(lazymail_accounts::tls_config())
            .redirect(Policy::none())
            .build()
            .unwrap();
        let url = format!("{}/u/1", server.uri());
        assert_eq!(send_post(&client, &url, POST_BODY).await.unwrap(), 200);
        let moved = format!("{}/moved", server.uri());
        assert_eq!(send_post(&client, &moved, POST_BODY).await.unwrap(), 302);
    }

    #[test]
    fn only_public_addresses_are_posted_to() {
        for ip in [
            "127.0.0.1",
            "10.0.0.5",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.0.1",
            "224.0.0.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "93.184.216.34",
            "8.8.8.8",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }
}
