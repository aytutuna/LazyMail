use std::collections::HashMap;
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD, Engine};
use lazymail_accounts::Provider;
use lazymail_store::Counts;

use crate::error::{not_found, Result};
use crate::html::{self, Cids, Mode};
use crate::shared::{AccountRt, Shared};
use crate::types::{
    AccountThread, FolderInfo, MailView, MessageHtml, MessageSummary, ThreadSummary, ViewInfo,
};

/// An inline image above this is left out of the HTML, and so are images past the total.
const MAX_INLINE_IMAGE: usize = 5 << 20;
const MAX_INLINE_TOTAL: usize = 20 << 20;

/// What a list returns when it is asked for no particular number.
const PAGE: usize = 50;

fn page(limit: u32) -> usize {
    if limit == 0 {
        PAGE
    } else {
        limit as usize
    }
}

fn is_gmail(acc: &AccountRt) -> bool {
    acc.account.lock().unwrap().provider == Provider::Gmail
}

/// Gmail's own labels by their plain names, with the role a list can recognise them by.
fn label_name(label: &str) -> (String, Option<&'static str>) {
    match label {
        "\\Sent" => ("Sent".into(), Some("sent")),
        "\\Draft" => ("Drafts".into(), Some("drafts")),
        _ => (label.trim_start_matches('\\').to_string(), None),
    }
}

/// The view that `views` lists with this role, found without counting anything: the Inbox, the
/// first folder with the role, or on Gmail the \Sent and \Draft labels.
fn role_view(acc: &AccountRt, role: &str) -> Result<Option<MailView>> {
    if role == "inbox" {
        return Ok(Some(MailView::Inbox));
    }
    let store = acc.store.lock().unwrap();
    let mut folders: Vec<_> = store
        .folders()?
        .into_iter()
        .filter(|f| f.role.as_deref() == Some(role))
        .collect();
    folders.sort_by_cached_key(|f| f.name.to_lowercase());
    if let Some(f) = folders.first() {
        return Ok(Some(MailView::Folder { id: f.id }));
    }
    let label = match role {
        "sent" => "\\Sent",
        "drafts" => "\\Draft",
        _ => return Ok(None),
    };
    Ok(is_gmail(acc).then(|| MailView::Label { name: label.into() }))
}

/// Sent and Drafts first, then the person's own folders and labels, then the places mail is
/// kept out of the way.
fn rank(role: Option<&str>) -> u8 {
    match role {
        Some("sent") => 0,
        Some("drafts") => 1,
        Some("archive") => 3,
        Some("all") => 4,
        Some("junk") => 5,
        Some("trash") => 6,
        _ => 2,
    }
}

impl Shared {
    pub(crate) fn folders(&self, account_id: &str) -> Result<Vec<FolderInfo>> {
        let acc = self.account(account_id)?;
        let store = acc.store.lock().unwrap();
        let counts: HashMap<i64, Counts> = store.folder_counts()?.into_iter().collect();
        Ok(store
            .folders()?
            .into_iter()
            .map(|f| {
                let c = counts.get(&f.id);
                FolderInfo {
                    id: f.id,
                    name: f.name,
                    role: f.role,
                    unread: c.map_or(0, |c| c.unread),
                    total: c.map_or(0, |c| c.total),
                }
            })
            .collect())
    }

    /// The Inbox, then the folders and labels of the account with their counts.
    pub(crate) fn views(&self, account_id: &str) -> Result<Vec<ViewInfo>> {
        let acc = self.account(account_id)?;
        let gmail = is_gmail(&acc);
        let store = acc.store.lock().unwrap();
        let inbox = store.scope_counts(&store.inbox_scope(gmail)?)?;
        let counts: HashMap<i64, Counts> = store.folder_counts()?.into_iter().collect();

        let mut rest = Vec::new();
        for f in store.folders()? {
            if f.role.as_deref() == Some("inbox") {
                continue;
            }
            let c = counts.get(&f.id);
            let name = f
                .name
                .strip_prefix("[Gmail]/")
                .or_else(|| f.name.strip_prefix("[Google Mail]/"))
                .filter(|_| gmail)
                .unwrap_or(&f.name)
                .to_string();
            rest.push(ViewInfo {
                view: MailView::Folder { id: f.id },
                name,
                role: f.role,
                unread: c.map_or(0, |c| c.unread),
                total: c.map_or(0, |c| c.total),
            });
        }
        // TODO(4b): a Gmail label made with no message under it is not listed until a message
        // carries it; the store keeps labels only on messages.
        for l in store.label_counts()? {
            if l.label == "\\Inbox" {
                continue;
            }
            let (name, role) = label_name(&l.label);
            rest.push(ViewInfo {
                view: MailView::Label { name: l.label },
                name,
                role: role.map(String::from),
                unread: l.counts.unread,
                total: l.counts.total,
            });
        }
        rest.sort_by_cached_key(|v| (rank(v.role.as_deref()), v.name.to_lowercase()));

        let mut out = vec![ViewInfo {
            view: MailView::Inbox,
            name: "Inbox".into(),
            role: Some("inbox".into()),
            unread: inbox.unread,
            total: inbox.total,
        }];
        out.extend(rest);
        Ok(out)
    }

    /// The view's messages, newest first.
    pub(crate) fn messages(
        &self,
        account_id: &str,
        view: &MailView,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<MessageSummary>> {
        let acc = self.account(account_id)?;
        let store = acc.store.lock().unwrap();
        let scope = view.scope(&store, is_gmail(&acc))?;
        Ok(store
            .scope_page(&scope, offset as usize, page(limit))?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// The view's conversations, the one with the newest message first.
    pub(crate) fn threads(
        &self,
        account_id: &str,
        view: &MailView,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ThreadSummary>> {
        let acc = self.account(account_id)?;
        let store = acc.store.lock().unwrap();
        let scope = view.scope(&store, is_gmail(&acc))?;
        Ok(store
            .scope_threads(&scope, offset as usize, page(limit))?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// The conversations of every account's view with this role ("inbox", "sent" and so on), the
    /// one with the newest message first. An account with no such view adds none.
    pub(crate) fn all_threads(
        &self,
        role: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<AccountThread>> {
        let (offset, limit) = (offset as usize, page(limit));
        let ids: Vec<String> = self
            .accounts
            .lock()
            .unwrap()
            .iter()
            .map(|a| a.id.clone())
            .collect();
        let mut rows = Vec::new();
        for id in ids {
            // An account removed since the ids were read is no longer in the list.
            let Ok(acc) = self.account(&id) else {
                continue;
            };
            let Some(view) = role_view(&acc, role)? else {
                continue;
            };
            // Each account can hold the first rows of the merged page, so it gives offset + limit.
            let n = (offset + limit).min(u32::MAX as usize) as u32;
            for thread in self.threads(&id, &view, 0, n)? {
                rows.push(AccountThread {
                    account_id: id.clone(),
                    thread,
                });
            }
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r.thread.newest.date));
        Ok(rows.into_iter().skip(offset).take(limit).collect())
    }

    /// The messages of a conversation without its deleted and spam mail or second copies.
    pub(crate) fn thread_messages(
        &self,
        account_id: &str,
        thread_id: i64,
    ) -> Result<Vec<MessageSummary>> {
        let acc = self.account(account_id)?;
        let hits = acc.store.lock().unwrap().thread_hits(thread_id)?;
        Ok(hits.into_iter().map(Into::into).collect())
    }

    /// The email's body as cleaned HTML for a reply or a forward: a part that can only style
    /// itself, with the links' real addresses and no style blocks.
    pub(crate) fn quote_html(&self, account_id: &str, message_id: i64) -> Result<Option<String>> {
        let acc = self.account(account_id)?;
        let m = acc
            .store
            .lock()
            .unwrap()
            .message(message_id)?
            .ok_or_else(|| not_found("message"))?;
        Ok(m.body_html
            .map(|h| html::clean(&h, Mode::Fragment, Arc::default()).html))
    }

    /// The email's HTML made safe to show, with the images it carries put in place. Images
    /// the account has not downloaded yet are fetched, when the server can be reached.
    pub(crate) fn image_addresses(&self, account_id: &str, message_id: i64) -> Result<Vec<String>> {
        let acc = self.account(account_id)?;
        let m = acc
            .store
            .lock()
            .unwrap()
            .message(message_id)?
            .ok_or_else(|| not_found("message"))?;
        Ok(m.body_html
            .as_deref()
            .map(web_addresses)
            .unwrap_or_default())
    }

    pub(crate) async fn message_html(
        &self,
        account_id: &str,
        message_id: i64,
    ) -> Result<MessageHtml> {
        let acc = self.account(account_id)?;
        let m = acc
            .store
            .lock()
            .unwrap()
            .message(message_id)?
            .ok_or_else(|| not_found("message"))?;
        // The store keeps a flat text of HTML-only mail so it can be searched; reading wants the
        // lines of the page, so only a text part that came with the email is used as it is.
        let text = |source: Option<&str>| match (m.body_text.as_deref(), source) {
            (Some(t), Some(h)) if !t.trim().is_empty() && t != lazymail_store::html_text(h) => {
                t.to_string()
            }
            (Some(t), None) => t.to_string(),
            (_, Some(h)) => html::to_text(h),
            (None, None) => String::new(),
        };
        let Some(source) = m.body_html.as_deref() else {
            return Ok(MessageHtml {
                html: None,
                text: text(None),
                remote_images: 0,
                links: Vec::new(),
                own_colours: false,
                shortened: false,
            });
        };

        let wanted = html::cid_references(source);
        let mut cids = Cids::new();
        let mut total = 0;
        for a in &m.attachments {
            let Some(key) = a.content_id.as_deref().map(html::cid_key) else {
                continue;
            };
            if !wanted.contains(&key)
                || cids.contains_key(&key)
                || !is_image_type(&a.mime)
                || a.size as usize > MAX_INLINE_IMAGE
                || total + a.size as usize > MAX_INLINE_TOTAL
            {
                continue;
            }
            let Ok(data) = self.attachment(account_id, message_id, a.id).await else {
                continue;
            };
            if data.len() > MAX_INLINE_IMAGE || total + data.len() > MAX_INLINE_TOTAL {
                continue;
            }
            total += data.len();
            cids.insert(
                key,
                format!("data:{};base64,{}", a.mime, STANDARD.encode(data)),
            );
        }

        let cleaned = html::clean(source, Mode::Email, Arc::new(cids));
        Ok(MessageHtml {
            html: Some(cleaned.with_link_slots()),
            text: text(Some(source)),
            remote_images: cleaned.remote_images,
            links: cleaned.links,
            own_colours: cleaned.own_colours,
            shortened: cleaned.shortened,
        })
    }
}

/// The web addresses an email's HTML names, for the sources the person allows once they ask for
/// its remote images. Every address in the text counts, in markup, CSS and plain text alike; one
/// that is only shown as text lets its host answer image requests and no more. A protocol-relative
/// address is https, as it is for the web view.
fn web_addresses(html: &str) -> Vec<String> {
    const MAX_ADDRESSES: usize = 200;
    const MAX_LENGTH: usize = 2048;
    let b = html.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i + 1 < b.len() && out.len() < MAX_ADDRESSES {
        if &b[i..i + 2] != b"//" {
            i += 1;
            continue;
        }
        let before = &b[..i];
        let scheme = [&b"https:"[..], &b"http:"[..]].into_iter().find(|s| {
            before.len() >= s.len() && before[before.len() - s.len()..].eq_ignore_ascii_case(s)
        });
        let start = match scheme {
            Some(s) => i - s.len(),
            None if before.last().is_some_and(|c| {
                c.is_ascii_alphanumeric() || b"_/:.-".contains(c) || *c >= 0x80
            }) =>
            {
                i += 2;
                continue;
            }
            None => i,
        };
        let end = b[i..]
            .iter()
            .position(|c| c.is_ascii_whitespace() || b"\"'<>()\\".contains(c))
            .map_or(b.len(), |n| i + n);
        // The cut falls on an ASCII byte or the end, so it is a character boundary.
        let address = &html[start..end];
        if end > i + 2 && address.len() <= MAX_LENGTH {
            let address = if scheme.is_some() {
                address.to_string()
            } else {
                format!("https:{address}")
            };
            if !out.contains(&address) {
                out.push(address);
            }
        }
        i = end.max(i + 2);
    }
    out
}

/// An image type that is safe to write into a data: URL.
fn is_image_type(mime: &str) -> bool {
    mime.strip_prefix("image/").is_some_and(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
    })
}

#[cfg(test)]
mod tests;
