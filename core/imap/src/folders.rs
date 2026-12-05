use std::collections::HashMap;
use std::sync::Mutex;

use lazymail_store::{folder_depth, Folder, Store};

use crate::conn::{Connection, RemoteFolder};
use crate::error::Result;

/// Holds the app's own synced settings, not mail.
pub const SETTINGS_FOLDER: &str = "Alazy";

const NAMES: &[(&str, &[&str])] = &[
    (
        "sent",
        &[
            "sent",
            "sent items",
            "sent mail",
            "sent messages",
            "gönderilmiş öğeler",
            "gönderilen öğeler",
            "gönderilenler",
            "gesendet",
            "gesendete elemente",
            "gesendete objekte",
            "éléments envoyés",
            "envoyés",
            "messages envoyés",
            "enviados",
            "elementos enviados",
            "correo enviado",
            "posta inviata",
            "inviati",
            "elementi inviati",
            "itens enviados",
            "mensagens enviadas",
            "verzonden",
            "verzonden items",
            "отправленные",
            "отправленные элементы",
            "送信済み",
            "送信済みアイテム",
            "已发送",
            "已发送邮件",
            "已发送项",
            "寄件備份",
            "已傳送郵件",
            "보낸편지함",
            "보낸 편지함",
        ],
    ),
    (
        "drafts",
        &[
            "drafts",
            "draft",
            "taslaklar",
            "entwürfe",
            "entwurf",
            "brouillons",
            "borradores",
            "bozze",
            "rascunhos",
            "concepten",
            "черновики",
            "下書き",
            "草稿",
            "草稿箱",
            "임시보관함",
            "임시 보관함",
        ],
    ),
    (
        "trash",
        &[
            "trash",
            "deleted items",
            "deleted messages",
            "bin",
            "silinmiş öğeler",
            "silinen öğeler",
            "çöp kutusu",
            "çöp",
            "papierkorb",
            "gelöschte elemente",
            "gelöschte objekte",
            "corbeille",
            "éléments supprimés",
            "papelera",
            "elementos eliminados",
            "cestino",
            "posta eliminata",
            "elementi eliminati",
            "lixeira",
            "itens excluídos",
            "itens eliminados",
            "prullenbak",
            "verwijderde items",
            "корзина",
            "удалённые",
            "удаленные",
            "удалённые элементы",
            "удаленные элементы",
            "ゴミ箱",
            "削除済みアイテム",
            "已删除邮件",
            "已删除项目",
            "刪除的郵件",
            "已刪除郵件",
            "휴지통",
            "지운편지함",
            "지운 편지함",
        ],
    ),
    (
        "junk",
        &[
            "junk",
            "junk email",
            "junk e-mail",
            "spam",
            "bulk mail",
            "gereksiz",
            "gereksiz e-posta",
            "istenmeyen e-posta",
            "junk-e-mail",
            "courrier indésirable",
            "indésirables",
            "correo no deseado",
            "correo basura",
            "no deseado",
            "posta indesiderata",
            "lixo",
            "lixo eletrônico",
            "lixo eletrónico",
            "ongewenste e-mail",
            "ongewenst",
            "спам",
            "нежелательная почта",
            "нежелательные",
            "迷惑メール",
            "垃圾邮件",
            "垃圾箱",
            "垃圾郵件",
            "스팸",
            "스팸 메일함",
            "정크 메일",
        ],
    ),
    (
        "archive",
        &[
            "archive",
            "archives",
            "arşiv",
            "archiv",
            "archivo",
            "archivados",
            "archivio",
            "arquivo",
            "archief",
            "архив",
            "アーカイブ",
            "归档",
            "存档",
            "封存",
            "보관함",
            "보관 처리됨",
        ],
    ),
];

const FLAGS: &[(&str, &str)] = &[
    ("\\sent", "sent"),
    ("\\drafts", "drafts"),
    ("\\trash", "trash"),
    ("\\junk", "junk"),
    ("\\archive", "archive"),
    ("\\all", "all"),
];

/// The role the server's SPECIAL-USE flag gives a folder, if any.
pub fn flagged_role(f: &RemoteFolder) -> Option<&'static str> {
    FLAGS.iter().find(|(flag, _)| f.has(flag)).map(|(_, r)| *r)
}

/// The role of a folder: its SPECIAL-USE flag when it has one, else its name in English or one
/// of the 12 languages of the first wave.
pub fn role_of(f: &RemoteFolder) -> Option<&'static str> {
    if f.name.eq_ignore_ascii_case("inbox") {
        return Some("inbox");
    }
    for (flag, role) in FLAGS {
        if f.has(flag) {
            return Some(role);
        }
    }
    // A folder of the person's own, such as "Clients/Trash", is not the Trash because of its
    // name. Servers that keep everything under INBOX (INBOX.Trash) count INBOX as the top.
    if depth(f) > usize::from(under_inbox(f)) {
        return None;
    }
    let last = match &f.delimiter {
        Some(d) if !d.is_empty() => f.name.rsplit(d.as_str()).next().unwrap_or(&f.name),
        _ => &f.name,
    };
    let last = last.trim().to_lowercase();
    NAMES
        .iter()
        .find(|(_, names)| names.contains(&last.as_str()))
        .map(|(role, _)| *role)
}

fn under_inbox(f: &RemoteFolder) -> bool {
    let first = match &f.delimiter {
        Some(d) if !d.is_empty() => f.name.split(d.as_str()).next().unwrap_or(&f.name),
        _ => &f.name,
    };
    first.eq_ignore_ascii_case("inbox")
}

fn flagged(f: &RemoteFolder) -> bool {
    FLAGS.iter().any(|(flag, _)| f.has(flag))
}

fn depth(f: &RemoteFolder) -> usize {
    folder_depth(&f.name, f.delimiter.as_deref())
}

/// Leaves each role on one folder: the one the server flags, else the least nested, else the
/// first by name. A person's own "Clients/Trash" must not stand in for the real Trash.
fn single_roles(wanted: &mut [(RemoteFolder, Option<&'static str>)]) {
    let key = |f: &RemoteFolder| (!flagged(f), depth(f), f.name.to_lowercase());
    let mut best: HashMap<&'static str, usize> = HashMap::new();
    for (i, (f, role)) in wanted.iter().enumerate() {
        let Some(role) = *role else { continue };
        match best.get(role) {
            Some(&j) if key(&wanted[j].0) <= key(f) => {}
            _ => {
                best.insert(role, i);
            }
        }
    }
    for (i, (_, role)) in wanted.iter_mut().enumerate() {
        if matches!(role, Some(r) if best.get(r) != Some(&i)) {
            *role = None;
        }
    }
}

/// The folder in a listing that holds a role, picked as `refresh` picks it, so the sync, drafts
/// and the Trash blobs agree on one folder.
pub(crate) fn role_folder_in(list: &[RemoteFolder], role: &str) -> Option<RemoteFolder> {
    let mut wanted: Vec<_> = list
        .iter()
        .filter(|f| !f.has("\\noselect") && !f.has("\\nonexistent"))
        .map(|f| (f.clone(), role_of(f)))
        .collect();
    single_roles(&mut wanted);
    wanted
        .into_iter()
        .find(|(_, r)| *r == Some(role))
        .map(|(f, _)| f)
}

/// Gmail syncs only these, as All Mail holds every message and the labels say where it sits.
fn gmail_wants(role: Option<&str>) -> bool {
    matches!(role, Some("all" | "junk" | "trash"))
}

fn rank(role: Option<&str>) -> u8 {
    match role {
        Some("inbox") => 0,
        Some("all") => 1,
        Some("sent") => 2,
        Some("drafts") => 3,
        Some("archive") => 4,
        None => 5,
        Some("junk") => 6,
        _ => 7,
    }
}

/// Brings the store's folder list in line with the server's and returns the folders to sync,
/// the Inbox first. Folders that are gone from the server leave the store with their mail.
pub(crate) async fn refresh(conn: &mut Connection, store: &Mutex<Store>) -> Result<Vec<Folder>> {
    let remote = conn.list_folders().await?;
    let gmail = conn.is_gmail();
    // A label deleted on another device must leave the list kept for labels with no mail yet.
    let listed: Vec<String> = remote.iter().map(|f| f.name.clone()).collect();
    let mut wanted: Vec<(RemoteFolder, Option<&'static str>)> = remote
        .into_iter()
        .filter(|f| !f.has("\\noselect") && !f.has("\\nonexistent"))
        .map(|f| {
            let role = role_of(&f);
            (f, role)
        })
        .collect();
    single_roles(&mut wanted);
    wanted.retain(|(_, role)| !gmail || gmail_wants(*role));
    wanted.sort_by(|a, b| (rank(a.1), &a.0.name).cmp(&(rank(b.1), &b.0.name)));

    let store = store.lock().unwrap();
    if gmail {
        store.keep_label_names(&listed.iter().map(String::as_str).collect::<Vec<_>>())?;
    }
    let mut out = Vec::new();
    for (f, role) in &wanted {
        let mut folder = store.upsert_folder(&f.name, *role)?;
        if role.is_none() && folder.role.is_some() {
            store.clear_role(folder.id)?;
            folder.role = None;
        }
        store.set_special_use(folder.id, flagged_role(f).is_some())?;
        store.set_delimiter(folder.id, f.delimiter.as_deref())?;
        out.push(folder);
    }
    for old in store.folders()? {
        if old.remote_id.is_none() && !out.iter().any(|f| f.id == old.id) {
            store.remove_folder(old.id)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, attrs: &[&str]) -> RemoteFolder {
        RemoteFolder {
            name: name.into(),
            delimiter: Some("/".into()),
            attributes: attrs.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn one_folder_keeps_each_role() {
        let roles = |list: &[(&str, &[&str])]| {
            let mut wanted: Vec<_> = list
                .iter()
                .map(|(n, a)| {
                    let f = folder(n, a);
                    let r = role_of(&f);
                    (f, r)
                })
                .collect();
            single_roles(&mut wanted);
            wanted.into_iter().map(|(_, r)| r).collect::<Vec<_>>()
        };
        // The server's own Trash wins over a person's folder that sorts first.
        assert_eq!(
            roles(&[("Clients/Trash", &[]), ("Trash", &["\\trash"])]),
            [None, Some("trash")]
        );
        // Without flags the least nested one does.
        assert_eq!(
            roles(&[("Clients/Trash", &[]), ("Trash", &[])]),
            [None, Some("trash")]
        );
        // Gmail drops the roles a label took, so Clients/Trash is not synced at all.
        let mut gmail: Vec<_> = [("[Gmail]/Trash", &["\\trash"][..]), ("Clients/Trash", &[])]
            .iter()
            .map(|(n, a)| {
                let f = folder(n, a);
                let r = role_of(&f);
                (f, r)
            })
            .collect();
        single_roles(&mut gmail);
        gmail.retain(|(_, r)| gmail_wants(*r));
        assert_eq!(gmail.len(), 1);
        assert_eq!(gmail[0].0.name, "[Gmail]/Trash");
        // A flagged folder wins even when it is nested deeper.
        assert_eq!(
            roles(&[("Trash", &[]), ("INBOX/Deleted", &["\\trash"])]),
            [None, Some("trash")]
        );
    }

    #[test]
    fn a_name_alone_makes_a_role_only_at_the_top_level() {
        assert_eq!(role_of(&folder("Clients/Archive", &[])), None);
        assert_eq!(role_of(&folder("Archive", &[])), Some("archive"));
        // Servers that keep everything under INBOX nest their own folders there.
        let mut under = folder("INBOX.Trash", &[]);
        under.delimiter = Some(".".into());
        assert_eq!(role_of(&under), Some("trash"));
        let mut deeper = folder("INBOX.Clients.Archive", &[]);
        deeper.delimiter = Some(".".into());
        assert_eq!(role_of(&deeper), None);
        // The delimiter decides what nests: a slash is part of the name here.
        let mut dotted = folder("Old/Archive", &[]);
        dotted.delimiter = Some(".".into());
        assert_eq!(role_of(&dotted), None);
        assert_eq!(
            role_of(&folder("Clients/Archive", &["\\archive"])),
            Some("archive")
        );
    }

    #[test]
    fn the_listing_and_the_sync_pick_the_same_folder() {
        let list = [
            folder("Clients/Drafts", &[]),
            folder("Drafts", &[]),
            folder("Zeta", &["\\drafts"]),
            folder("Gone", &["\\drafts", "\\noselect"]),
        ];
        assert_eq!(role_folder_in(&list, "drafts").unwrap().name, "Zeta");
        assert_eq!(role_folder_in(&list[..2], "drafts").unwrap().name, "Drafts");
        assert!(role_folder_in(&list[..1], "drafts").is_none());
        assert!(role_folder_in(&list, "trash").is_none());
    }

    #[test]
    fn flags_win_over_names() {
        assert_eq!(role_of(&folder("Gesendet", &["\\trash"])), Some("trash"));
        assert_eq!(
            role_of(&folder("[Gmail]/All Mail", &["\\all"])),
            Some("all")
        );
        assert_eq!(role_of(&folder("inbox", &[])), Some("inbox"));
    }

    #[test]
    fn names_are_read_in_the_first_wave_of_languages() {
        for (name, role) in [
            ("Sent Items", "sent"),
            ("Gönderilmiş Öğeler", "sent"),
            ("INBOX/Gesendete Elemente", "sent"),
            ("Éléments envoyés", "sent"),
            ("Elementos enviados", "sent"),
            ("Taslaklar", "drafts"),
            ("Entwürfe", "drafts"),
            ("Brouillons", "drafts"),
            ("Borradores", "drafts"),
            ("Silinmiş Öğeler", "trash"),
            ("Papierkorb", "trash"),
            ("Corbeille", "trash"),
            ("Papelera", "trash"),
            ("Gereksiz E-posta", "junk"),
            ("Junk-E-Mail", "junk"),
            ("Courrier indésirable", "junk"),
            ("Correo no deseado", "junk"),
            ("Arşiv", "archive"),
            ("Archiv", "archive"),
            ("Archivo", "archive"),
            ("Posta inviata", "sent"),
            ("Bozze", "drafts"),
            ("Cestino", "trash"),
            ("Posta indesiderata", "junk"),
            ("Archivio", "archive"),
            ("Itens enviados", "sent"),
            ("Rascunhos", "drafts"),
            ("Lixeira", "trash"),
            ("Lixo eletrônico", "junk"),
            ("Arquivo", "archive"),
            ("Verzonden items", "sent"),
            ("Concepten", "drafts"),
            ("Prullenbak", "trash"),
            ("Ongewenste e-mail", "junk"),
            ("Archief", "archive"),
            ("Отправленные", "sent"),
            ("Черновики", "drafts"),
            ("Корзина", "trash"),
            ("Спам", "junk"),
            ("Архив", "archive"),
            ("送信済みアイテム", "sent"),
            ("下書き", "drafts"),
            ("ゴミ箱", "trash"),
            ("迷惑メール", "junk"),
            ("アーカイブ", "archive"),
            ("已发送邮件", "sent"),
            ("草稿", "drafts"),
            ("已删除邮件", "trash"),
            ("垃圾邮件", "junk"),
            ("归档", "archive"),
            ("寄件備份", "sent"),
            ("刪除的郵件", "trash"),
            ("垃圾郵件", "junk"),
            ("封存", "archive"),
            ("보낸편지함", "sent"),
            ("임시보관함", "drafts"),
            ("휴지통", "trash"),
            ("스팸", "junk"),
            ("보관함", "archive"),
        ] {
            assert_eq!(role_of(&folder(name, &[])), Some(role), "{name}");
        }
        assert_eq!(role_of(&folder("Receipts", &[])), None);
    }

    #[test]
    fn gmail_keeps_three_folders() {
        assert!(gmail_wants(Some("all")));
        assert!(gmail_wants(Some("junk")));
        assert!(gmail_wants(Some("trash")));
        assert!(!gmail_wants(Some("sent")));
        assert!(!gmail_wants(Some("inbox")));
        assert!(!gmail_wants(None));
    }
}
