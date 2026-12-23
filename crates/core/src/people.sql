-- People: what the user calls them, who matters, when the user last wrote to them, and which sent mail went to whom.
ALTER TABLE contacts ADD COLUMN alias TEXT NOT NULL DEFAULT '';
ALTER TABLE contacts ADD COLUMN vip INTEGER NOT NULL DEFAULT 0;
ALTER TABLE contacts ADD COLUMN last_sent INTEGER NOT NULL DEFAULT 0;
-- One line per recipient of mail the user sent.
CREATE TABLE written (
  email TEXT NOT NULL, date INTEGER NOT NULL, message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE, PRIMARY KEY (email, date, message_id)
) WITHOUT ROWID;
CREATE INDEX written_message ON written(message_id);
-- Blind copies by Message-ID, because Ugot's own mail leaves without that header: the copy the server keeps never has it.
-- '[]' is known to have none; no line means nobody looked. subject and sent_at find mail whose id the server replaced.
CREATE TABLE blind (
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, message_id TEXT NOT NULL,
  bcc TEXT NOT NULL, subject TEXT NOT NULL DEFAULT '', sent_at INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (account_id, message_id)
) WITHOUT ROWID;
CREATE INDEX messages_from ON messages(from_email, date);
CREATE INDEX messages_files ON messages(from_email, date) WHERE attachments != '[]';
INSERT OR IGNORE INTO written SELECT lower(json_extract(p.value, '$.email')), m.date, m.id FROM messages m, json_each(m.to_json) p WHERE m.role = 'sent';
INSERT OR IGNORE INTO written SELECT lower(json_extract(p.value, '$.email')), m.date, m.id FROM messages m, json_each(m.cc_json) p WHERE m.role = 'sent';
UPDATE contacts SET last_sent = COALESCE((SELECT MAX(date) FROM written w WHERE w.email = contacts.email), 0) WHERE sent > 0;
