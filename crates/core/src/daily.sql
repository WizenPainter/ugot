-- New replies to a muted conversation skip the inbox.
ALTER TABLE threads ADD COLUMN muted INTEGER NOT NULL DEFAULT 0;
-- Senders whose new mail goes straight to 'trash' or 'spam'.
CREATE TABLE blocked (email TEXT PRIMARY KEY, goes_to TEXT NOT NULL, since INTEGER NOT NULL) WITHOUT ROWID;
