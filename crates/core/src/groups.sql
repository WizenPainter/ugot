-- What the user calls the account, and the group it is in. Empty means none.
ALTER TABLE accounts ADD COLUMN label TEXT NOT NULL DEFAULT '';
ALTER TABLE accounts ADD COLUMN group_name TEXT NOT NULL DEFAULT '';
