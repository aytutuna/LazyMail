use std::collections::HashMap;
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD, Engine};
use lazymail_accounts::Provider;
use lazymail_store::{Counts, LabelCount};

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

pub(crate) fn is_gmail(acc: &AccountRt) -> bool {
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
/// first folder with the role (one the server flagged before one named like it), or on Gmail the \Sent and \Draft labels.
pub(crate) fn role_view(acc: &AccountRt, role: &str) -> Result<Option<MailView>> {
    if role == "inbox" {
        return Ok(Some(MailView::Inbox));
    }
    let store = acc.store.lock().unwrap();
    if let Some(f) = store.role_folder(role)? {
        return Ok(Some(MailView::Folder { id: f.id }));
    }
    let label = match role {
        "sent" => "\\Sent",
        "drafts" => "\\Draft",
        _ => return Ok(None),
    };
    Ok(is_gmail(acc).then(|| MailView::Label { name: label.into() }))
}

/// A folder's name as the lists show it: Gmail's own folders without their prefix.
fn shown_name(name: &str, gmail: bool) -> String {
    name.strip_prefix("[Gmail]/")
        .or_else(|| name.strip_prefix("[Google Mail]/"))
        .filter(|_| gmail)
        .unwrap_or(name)
        .to_string()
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

    /// The folders in the order `views` lists them, with the names it shows and no counts.
    pub(crate) fn folder_list(&self, account_id: &str) -> Result<Vec<FolderInfo>> {
        let acc = self.account(account_id)?;
        let gmail = is_gmail(&acc);
        let mut folders = acc.store.lock().unwrap().folders()?;
        folders.sort_by_cached_key(|f| {
            let inbox = f.role.as_deref() == Some("inbox");
            (
                !inbox,
                rank(f.role.as_deref()),
                shown_name(&f.name, gmail).to_lowercase(),
            )
        });
        Ok(folders
            .into_iter()
            .map(|f| FolderInfo {
                id: f.id,
                name: shown_name(&f.name, gmail),
                role: f.role,
                unread: 0,
                total: 0,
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

        let delimiters = store.delimiters()?;
        let mut rest = Vec::new();
        for f in store.folders()? {
            if f.role.as_deref() == Some("inbox") {
                continue;
            }
            let c = counts.get(&f.id);
            let name = shown_name(&f.name, gmail);
            rest.push(ViewInfo {
                view: MailView::Folder { id: f.id },
                name,
                role: f.role,
                unread: c.map_or(0, |c| c.unread),
                total: c.map_or(0, |c| c.total),
                delimiter: delimiters.get(&f.id).cloned(),
            });
        }
        let mut labels = store.label_counts()?;
        // A label made with New folder has no message under it yet.
        for name in store.label_names()? {
            if !labels.iter().any(|l| l.label == name) {
                labels.push(LabelCount {
                    label: name,
                    counts: Counts {
                        total: 0,
                        unread: 0,
                    },
                });
            }
        }
        for l in labels {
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
                delimiter: Some("/".into()),
            });
        }
        rest.sort_by_cached_key(|v| (rank(v.role.as_deref()), v.name.to_lowercase()));

        let mut out = vec![ViewInfo {
            view: MailView::Inbox,
            name: "Inbox".into(),
            role: Some("inbox".into()),
            unread: inbox.unread,
            total: inbox.total,
            delimiter: None,
        }];
        out.extend(rest);
        Ok(out)
    }

    /// How many unread messages one view holds, counted for that view alone.
    pub(crate) fn view_unread(&self, account_id: &str, view: &MailView) -> Result<u32> {
        let acc = self.account(account_id)?;
        let store = acc.store.lock().unwrap();
        let scope = view.scope(&store, is_gmail(&acc))?;
        Ok(store.scope_counts(&scope)?.unread)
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

    /// The messages of a conversation that the view holds, oldest first: what a row of that
    /// view's list stands for, in the Trash and Junk too.
    pub(crate) fn view_thread_messages(
        &self,
        account_id: &str,
        view: &MailView,
        thread_id: i64,
        every_copy: bool,
    ) -> Result<Vec<MessageSummary>> {
        let acc = self.account(account_id)?;
        let store = acc.store.lock().unwrap();
        let scope = view.scope(&store, is_gmail(&acc))?;
        Ok(store
            .scope_thread_hits(&scope, thread_id, every_copy)?
            .into_iter()
            .map(Into::into)
            .collect())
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

    /// Where the email's remote images would load from: the `image_addresses` of `message_html`.
    pub(crate) fn message_image_addresses(
        &self,
        account_id: &str,
        message_id: i64,
        block_lazy_images: bool,
    ) -> Result<Vec<String>> {
        let acc = self.account(account_id)?;
        let m = acc
            .store
            .lock()
            .unwrap()
            .message(message_id)?
            .ok_or_else(|| not_found("message"))?;
        Ok(m.body_html
            .map(|h| {
                html::clean_email(&h, Arc::default(), false, block_lazy_images).image_addresses
            })
            .unwrap_or_default())
    }

    /// The email's HTML made safe to show, with the images it carries put in place. Images
    /// the account has not downloaded yet are fetched, when the server can be reached. The
    /// images on the web stay out unless `allow_images` is set, and then they come back only
    /// where an image goes: nothing else in the email changes. `block_lazy_images` also drops the
    /// images of style rules that load only on hover, click or print.
    pub(crate) async fn message_html(
        &self,
        account_id: &str,
        message_id: i64,
        allow_images: bool,
        block_lazy_images: bool,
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
            let text = text(None);
            if text.trim().is_empty() {
                return Ok(MessageHtml {
                    html: None,
                    text,
                    remote_images: 0,
                    trackers: 0,
                    image_addresses: Vec::new(),
                    links: Vec::new(),
                    own_colours: false,
                    shortened: false,
                    inline_attachments: Vec::new(),
                });
            }
            let cleaned = html::clean(&html::text_to_html(&text), Mode::Email, Arc::default());
            return Ok(MessageHtml {
                html: Some(cleaned.with_link_slots()),
                text,
                remote_images: 0,
                trackers: 0,
                image_addresses: Vec::new(),
                links: cleaned.links,
                own_colours: false,
                shortened: cleaned.shortened,
                inline_attachments: Vec::new(),
            });
        };

        let wanted = html::cid_references(source);
        let mut cids = Cids::new();
        let mut total = 0;
        let mut put_in = Vec::new();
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
            let uri = format!("data:{};base64,{}", a.mime, STANDARD.encode(data));
            put_in.push((a.id, key.clone()));
            cids.insert(key, uri);
        }

        let cleaned = html::clean_email(source, Arc::new(cids), allow_images, block_lazy_images);
        let inline_attachments = put_in
            .into_iter()
            .filter(|(_, key)| cleaned.cids_used.contains(key))
            .map(|(id, _)| id)
            .collect();
        Ok(MessageHtml {
            html: Some(cleaned.with_link_slots()),
            text: text(Some(source)),
            remote_images: cleaned.remote_images,
            trackers: cleaned.trackers,
            image_addresses: cleaned.image_addresses,
            links: cleaned.links,
            own_colours: cleaned.own_colours,
            shortened: cleaned.shortened,
            inline_attachments,
        })
    }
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
