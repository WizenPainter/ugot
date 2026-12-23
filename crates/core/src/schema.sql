CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE accounts (
  id INTEGER PRIMARY KEY AUTOINCREMENT, email TEXT NOT NULL UNIQUE, name TEXT NOT NULL DEFAULT '', signature TEXT NOT NULL DEFAULT '',
  provider TEXT NOT NULL, auth TEXT NOT NULL, settings TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'connecting', error TEXT, synced_at INTEGER
);
CREATE TABLE folders (
  id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  path TEXT NOT NULL, role TEXT NOT NULL, uid_validity INTEGER, last_uid INTEGER, UNIQUE(account_id, path), UNIQUE(account_id, role)
);
CREATE TABLE threads (
  id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  snoozed_until INTEGER, bumped_at INTEGER NOT NULL DEFAULT 0
);
-- folder_id/uid: where the message really is on the server. role/seen/flagged:
-- how the user wants it. dirty != 0: the two may differ, sync must reconcile.
CREATE TABLE messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  thread_id INTEGER NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  folder_id INTEGER REFERENCES folders(id) ON DELETE SET NULL, uid INTEGER,
  role TEXT NOT NULL, seen INTEGER NOT NULL, flagged INTEGER NOT NULL, dirty INTEGER NOT NULL DEFAULT 0,
  message_id TEXT NOT NULL, refs TEXT NOT NULL, subject TEXT NOT NULL, from_name TEXT NOT NULL, from_email TEXT NOT NULL,
  reply_to TEXT NOT NULL, to_json TEXT NOT NULL, cc_json TEXT NOT NULL, date INTEGER NOT NULL, snippet TEXT NOT NULL,
  attachments TEXT NOT NULL, category TEXT NOT NULL, category_by_server INTEGER NOT NULL, unsubscribe TEXT,
  UNIQUE(account_id, message_id)
);
CREATE INDEX messages_thread ON messages(thread_id, date);
-- Covers the list and unread queries, so they never touch (or decrypt) the messages themselves.
CREATE INDEX messages_role ON messages(role, thread_id, date, account_id, seen, from_email, category, category_by_server);
CREATE INDEX messages_uid ON messages(folder_id, uid);
CREATE INDEX messages_dirty ON messages(account_id) WHERE dirty != 0;
CREATE INDEX messages_flagged ON messages(thread_id) WHERE flagged = 1;
CREATE INDEX threads_snoozed ON threads(snoozed_until) WHERE snoozed_until IS NOT NULL;
-- Bodies apart from the rows that lists scan.
CREATE TABLE bodies (message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE, text TEXT NOT NULL, html TEXT NOT NULL);
CREATE TABLE message_refs (
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, ref TEXT NOT NULL,
  thread_id INTEGER NOT NULL REFERENCES threads(id) ON DELETE CASCADE, PRIMARY KEY (account_id, ref, thread_id)
) WITHOUT ROWID;
CREATE INDEX message_refs_thread ON message_refs(thread_id);
CREATE TABLE contacts (email TEXT PRIMARY KEY, name TEXT NOT NULL, sent INTEGER NOT NULL DEFAULT 0, category TEXT) WITHOUT ROWID;
CREATE TABLE drafts (id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, json TEXT NOT NULL, author TEXT NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE outbox (
  id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  json TEXT NOT NULL, message_id TEXT NOT NULL, send_at INTEGER NOT NULL, status TEXT NOT NULL DEFAULT 'queued', error TEXT
);
CREATE VIRTUAL TABLE fts USING fts5(subject, sender, recipients, body, tokenize = 'unicode61 remove_diacritics 2');
CREATE TRIGGER messages_fts AFTER DELETE ON messages BEGIN DELETE FROM fts WHERE rowid = old.id; END;
