-- The user's own folders (Gmail: labels) live beside the four that Ugot needs, with the role 'folder'.
-- name: readable, "Clients/Acme". change: create, rename or delete, until the server has it.
-- was: what the server still calls it (JMAP: its old name). Empty when nothing is pending.
-- SQLite cannot take back UNIQUE(account_id, role), so the table is made again. Dropping it empties
-- messages.folder_id, hence the detour.
CREATE TEMP TABLE places AS SELECT id, folder_id FROM messages WHERE folder_id IS NOT NULL;
CREATE TEMP TABLE old_folders AS SELECT * FROM folders;
DROP TABLE folders;
CREATE TABLE folders (
  id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  path TEXT NOT NULL, role TEXT NOT NULL, uid_validity INTEGER, last_uid INTEGER,
  name TEXT NOT NULL DEFAULT '', change TEXT NOT NULL DEFAULT '', was TEXT NOT NULL DEFAULT '', UNIQUE(account_id, path)
);
CREATE UNIQUE INDEX folders_role ON folders(account_id, role) WHERE role != 'folder';
INSERT INTO folders (id, account_id, path, role, uid_validity, last_uid) SELECT id, account_id, path, role, uid_validity, last_uid FROM old_folders;
UPDATE messages SET folder_id = (SELECT p.folder_id FROM places p WHERE p.id = messages.id) WHERE id IN (SELECT id FROM places);
DROP TABLE places;
DROP TABLE old_folders;
-- Which of the user's folders a message is in. A message with the role 'folder' is in one; with labels any message can be in many.
-- change: 1 added here, -1 taken away here, until the server has it. Only used with labels.
CREATE TABLE filed (
  folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE, message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  change INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (folder_id, message_id)
) WITHOUT ROWID;
CREATE INDEX filed_message ON filed(message_id, folder_id, change);
-- Gmail and servers like it: folders are labels, and a message can have several.
ALTER TABLE accounts ADD COLUMN labels INTEGER NOT NULL DEFAULT 0;
UPDATE accounts SET labels = 1 WHERE provider = 'google';
