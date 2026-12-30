-- When a message came into the trash or among spam. Its own date says nothing about that: what was thrown away today may be years old.
-- A trigger, so that no way of getting there can forget it.
ALTER TABLE messages ADD COLUMN binned_at INTEGER;
-- Nobody knows it of those that are there already, so for them it begins now. That is written down once, see `prune`: to write it into each of them
-- took longer than all the rest of an update.
INSERT OR REPLACE INTO settings VALUES ('binned_since', CAST(strftime('%s', 'now') AS INTEGER) * 1000);
CREATE INDEX messages_binned ON messages(binned_at) WHERE binned_at IS NOT NULL;
CREATE TRIGGER messages_binned_new AFTER INSERT ON messages WHEN new.role IN ('trash', 'spam') BEGIN
  UPDATE messages SET binned_at = CAST(strftime('%s', 'now') AS INTEGER) * 1000 WHERE id = new.id;
END;
CREATE TRIGGER messages_binned_moved AFTER UPDATE OF role ON messages WHEN new.role != old.role BEGIN
  UPDATE messages SET binned_at = CASE WHEN new.role IN ('trash', 'spam') THEN CAST(strftime('%s', 'now') AS INTEGER) * 1000 END WHERE id = new.id;
END;
