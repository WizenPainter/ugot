-- What a message is called by servers without folders and numbers (POP, JMAP).
-- message_id is NULL once the mail is gone here, so that it is not fetched again.
CREATE TABLE remote (
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, remote_id TEXT NOT NULL,
  message_id INTEGER REFERENCES messages(id) ON DELETE SET NULL, PRIMARY KEY (account_id, remote_id)
) WITHOUT ROWID;
CREATE INDEX remote_message ON remote(message_id);
-- The whole message, for sent mail with attachments that no server has a copy of.
CREATE TABLE sources (message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE, raw BLOB NOT NULL);
