/// Runs `$body` with the account's mail server reached as `$m`: an IMAP connection wrapped in
/// `$imap`, or Graph wrapped in `$graph`. The body's value comes back after the connection is
/// closed. An account without a mail server returns from the calling function.
macro_rules! on_server {
    ($sh:expr, $acc:expr, $imap:ident, $graph:ident, |$m:ident| $body:expr) => {
        match $acc.mode() {
            lazymail_accounts::MailAccess::Imap => {
                let imap = $acc
                    .imap()
                    .ok_or_else(|| $crate::error::invalid("no mail server"))?;
                let mut conn = imap.connect().await?;
                let out = {
                    let mut $m = $imap {
                        conn: &mut conn,
                        store: &$acc.store,
                    };
                    $body
                };
                conn.logout().await;
                out
            }
            lazymail_accounts::MailAccess::Graph => {
                let store = $sh.open_store(&$acc)?;
                let mut $m = $graph {
                    graph: &*$acc.graph,
                    store: &store,
                };
                $body
            }
            lazymail_accounts::MailAccess::None => {
                return Err($crate::error::CoreError::Unsupported {
                    detail: "this account has no mail server".into(),
                })
            }
        }
    };
}

pub(crate) use on_server;
