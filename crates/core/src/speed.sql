-- What a search has to know of each message it finds, without touching (or decrypting) the messages themselves.
CREATE INDEX messages_brief ON messages(id, role, thread_id, date, account_id, seen);
-- Newsletters by sender, answered from here alone.
CREATE INDEX messages_lists ON messages(from_email, date, role, account_id, seen) WHERE unsubscribe IS NOT NULL;
