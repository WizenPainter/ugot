//! Asks the server's copy of a sent message whom it went to blind. Only for mail
//! stored before that was kept, and only when the user looks at it.

use crate::{imap::Item, mime, Error, Result, Shared};
use ugot_core::{people::is_own_id, Account, Address, Protocol, Role};

/// `None`: the copy does not say, which with mail from Ugot itself means nothing.
pub async fn fetch(shared: &Shared, message: i64) -> Result<Option<Vec<Address>>> {
    let gone = || Error::Invalid(t!("This message is no longer here").into());
    let m = shared.store.message(message)?.filter(|m| m.role == Role::Sent).ok_or_else(gone)?;
    if m.bcc.is_some() { return Ok(m.bcc) }
    let account = shared.store.account(m.account_id)?.ok_or_else(gone)?;
    let Some(head) = header(shared, &account, message, "MESSAGE-ID BCC").await? else { return Ok(None) };
    let bcc = mime::blind_copies(&head);
    if bcc.is_empty() && is_own_id(&m.message_id) { return Ok(None) }
    shared.store.set_bcc(message, &bcc)?;
    Ok(Some(bcc))
}

/// These fields of the header, or more. `None` when there is nothing more to ask.
pub async fn header(shared: &Shared, account: &Account, message: i64, fields: &str) -> Result<Option<Vec<u8>>> {
    if let Some(raw) = shared.store.source(message)? { return Ok(Some(raw)) }
    // Over POP the only copy is here, and over JMAP this mail was always read whole.
    if account.settings.protocol != Protocol::Imap { return Ok(None) }
    let Some((path, uid)) = shared.store.location(message)? else { return Ok(None) };
    let mut imap = shared.imap(account).await?;
    imap.examine(&path).await?;
    let items = imap.fetch(&uid.to_string(), &format!("(UID BODY.PEEK[HEADER.FIELDS ({fields})])")).await?.0;
    let _ = imap.run(crate::imap::Cmd::new("LOGOUT")).await;
    let want = shared.store.message(message)?.map(|m| m.message_id);
    // The number may stand for another message by now.
    Ok(items.into_iter().find(|i| i.uid() == uid).and_then(|mut i: Item| i.body()).filter(|h| mime::id_of(h) == want))
}
