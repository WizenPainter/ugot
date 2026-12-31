//! Mail on servers that name messages themselves instead of numbering them per folder.

use crate::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

/// Nothing there has another copy of mail that was sent, and what came may be gone from the server any time.
pub(crate) fn is_pop(c: &Connection, account: i64) -> Result<bool> { Ok(c.query_row("SELECT json_extract(settings, '$.protocol') = 'pop' FROM accounts WHERE id = ?", [account], |r| r.get(0))?) }

impl Store {
    /// Every name known for this account, with the message it stands for if that is still here.
    pub fn remote(&self, account_id: i64) -> Result<HashMap<String, Option<i64>>> {
        let c = self.write();
        let mut s = c.prepare_cached("SELECT remote_id, message_id FROM remote WHERE account_id = ?")?;
        let v = s.query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    pub fn remote_message(&self, account_id: i64, remote_id: &str) -> Result<Option<i64>> {
        Ok(self.write().query_row("SELECT message_id FROM remote WHERE account_id = ? AND remote_id = ?", params![account_id, remote_id], |r| r.get(0)).optional()?.flatten())
    }
    pub fn remote_of(&self, message_id: i64) -> Result<Vec<String>> {
        let c = self.write();
        let mut s = c.prepare_cached("SELECT remote_id FROM remote WHERE message_id = ?")?;
        let v = s.query_map([message_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }
    pub fn link_remote(&self, account_id: i64, remote_id: &str, message_id: Option<i64>) -> Result<()> {
        self.write().execute("INSERT INTO remote VALUES (?, ?, ?) ON CONFLICT DO UPDATE SET message_id = excluded.message_id", params![account_id, remote_id, message_id])?;
        Ok(())
    }
    pub fn unlink_remote(&self, account_id: i64, remote_id: &str) -> Result<()> {
        self.write().execute("DELETE FROM remote WHERE account_id = ? AND remote_id = ?", params![account_id, remote_id])?;
        Ok(())
    }
    /// A stored message by its Message-ID.
    pub fn find_message(&self, account_id: i64, message_id: &str) -> Result<Option<(i64, Role)>> {
        Ok(self.write().query_row("SELECT id, role FROM messages WHERE account_id = ? AND message_id = ?", params![account_id, message_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    /// All that the server calls by this Message-ID: the one that goes by it here, and then those that got another because it was taken.
    pub fn all_called(&self, account_id: i64, message_id: &str) -> Result<Vec<i64>> {
        let mut all: Vec<i64> = self.find_message(account_id, message_id)?.map(|m| m.0).into_iter().collect();
        let c = self.write();
        let mut s = c.prepare_cached("SELECT o.id FROM messages o WHERE o.thread_id IN (SELECT thread_id FROM message_refs WHERE account_id = ?1 AND ref = ?2)
            AND o.account_id = ?1 AND o.message_id LIKE '%@ugot.local>' AND json_extract(o.refs, '$[#-1]') = ?2 ORDER BY o.id")?;
        for id in s.query_map(params![account_id, message_id], |r| r.get(0))? { all.push(id?); }
        Ok(all)
    }

    /// A stored message by its number in a folder.
    pub fn message_at(&self, account_id: i64, path: &str, validity: u32, uid: u32) -> Result<Option<(i64, Role)>> {
        Ok(self.write().query_row("SELECT m.id, m.role FROM messages m JOIN folders f ON f.id = m.folder_id WHERE f.account_id = ? AND f.path = ? AND f.uid_validity = ? AND m.uid = ?", params![account_id, path, validity, uid], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    /// Whether what came over POP is this message. Its time is that of its arrival, which one that was sent from here does not have.
    /// The files, with their sizes, and the HTML with its pictures count where they were read the way POP does it. A forgery may differ in nothing else.
    pub fn is_it(&self, id: i64, m: &IncomingMessage) -> Result<bool> {
        let c = self.write();
        let (subject, from, text, html, files): (String, String, String, String, bool) = c.query_row("SELECT m.subject, m.from_email, b.text, b.html, EXISTS (SELECT 1 FROM remote r WHERE r.message_id = m.id) OR EXISTS (SELECT 1 FROM sources s WHERE s.message_id = m.id)
            FROM messages m JOIN bodies b ON b.message_id = m.id WHERE m.id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        use crate::threads::alike;
        Ok(from == m.from.email.to_lowercase() && alike(&subject, &m.subject) && alike(&text, &m.text) && (!files || alike(&html, &m.html) && crate::threads::same_files(&c, id, m, true)?))
    }

    /// The names by which this message's attachments can be fetched.
    pub fn set_attachments(&self, message_id: i64, attachments: &[Attachment]) -> Result<()> {
        self.write().execute("UPDATE messages SET attachments = ? WHERE id = ?", params![serde_json::to_string(attachments)?, message_id])?;
        Ok(())
    }
    /// The server no longer has this folder. Its messages lose their place but stay.
    pub fn forget_folder(&self, folder_id: i64) -> Result<()> {
        self.transact(|c| {
            c.execute("UPDATE messages SET uid = NULL WHERE folder_id = ?", [folder_id])?;
            c.execute("DELETE FROM folders WHERE id = ?", [folder_id])?;
            Ok(())
        })
    }

    pub fn keep_source(&self, message_id: i64, raw: &[u8]) -> Result<()> {
        self.write().execute("INSERT OR REPLACE INTO sources VALUES (?, ?)", params![message_id, raw])?;
        Ok(())
    }
    pub fn source(&self, message_id: i64) -> Result<Option<Vec<u8>>> {
        Ok(self.read().query_row("SELECT raw FROM sources WHERE message_id = ?", [message_id], |r| r.get(0)).optional()?)
    }

    /// When the oldest message was sent that has no known place on the server.
    /// The oldest message of a renumbered folder that has not been found again.
    pub fn oldest_lost(&self, folder_id: i64) -> Result<Option<i64>> { Ok(self.write().query_row("SELECT MIN(date) FROM messages WHERE folder_id = ? AND uid IS NULL", [folder_id], |r| r.get(0))?) }
    pub fn oldest_unplaced(&self, account_id: i64) -> Result<Option<i64>> {
        Ok(self.write().query_row("SELECT MIN(date) FROM messages WHERE account_id = ? AND folder_id IS NULL", [account_id], |r| r.get(0))?)
    }
}
