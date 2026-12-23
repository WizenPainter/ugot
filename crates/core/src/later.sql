-- Mail the user waits for an answer to, by Message-ID because it is written down before its copy in Sent is here.
-- due: the time has come and it is back in the inbox. bounced: it never arrived.
CREATE TABLE reminders (
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, message_id TEXT NOT NULL,
  subject TEXT NOT NULL, to_json TEXT NOT NULL, since INTEGER NOT NULL, due_at INTEGER NOT NULL,
  due INTEGER NOT NULL DEFAULT 0, bounced INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (account_id, message_id)
) WITHOUT ROWID;
-- 1: written by a machine, such as an out-of-office note. 2: a message could not be delivered.
ALTER TABLE messages ADD COLUMN automatic INTEGER NOT NULL DEFAULT 0;
-- Minutes east of UTC, from the Date header of the latest mail they wrote themselves.
ALTER TABLE contacts ADD COLUMN utc_offset INTEGER;
ALTER TABLE contacts ADD COLUMN offset_at INTEGER NOT NULL DEFAULT 0;
-- The time zone the user gave them, such as 'Asia/Singapore'. It wins over the offset.
ALTER TABLE contacts ADD COLUMN zone TEXT NOT NULL DEFAULT '';
-- The time the user chose, for what is sent later. send_at moves with every attempt.
ALTER TABLE outbox ADD COLUMN planned INTEGER;
