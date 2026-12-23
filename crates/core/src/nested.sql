-- Groups of accounts, which can be inside each other. Accounts and groups with the same parent
-- share one order; whoever was never moved comes last, groups first.
CREATE TABLE account_groups (
  id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, parent INTEGER REFERENCES account_groups(id),
  position INTEGER NOT NULL DEFAULT 1000000, collapsed INTEGER NOT NULL DEFAULT 0
);
ALTER TABLE accounts ADD COLUMN group_id INTEGER REFERENCES account_groups(id) ON DELETE SET NULL;
ALTER TABLE accounts ADD COLUMN position INTEGER NOT NULL DEFAULT 1000000;
-- "/" separates the names in a path such as Work/Clients.
INSERT INTO account_groups (name) SELECT replace(group_name, '/', '-') FROM accounts WHERE group_name <> '' GROUP BY replace(group_name, '/', '-') ORDER BY min(id);
UPDATE accounts SET group_id = (SELECT g.id FROM account_groups g WHERE g.name = replace(group_name, '/', '-')) WHERE group_name <> '';
ALTER TABLE accounts DROP COLUMN group_name;
