-- Sent, but the copy is not in Sent yet. Apart from the outbox, so that nothing in here can ever be sent again.
CREATE TABLE unfiled (
  id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  message_id TEXT NOT NULL, subject TEXT NOT NULL, raw BLOB NOT NULL, told INTEGER NOT NULL DEFAULT 0
);
