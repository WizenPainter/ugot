-- The inbox tabs this account shows, such as "primary,social". Empty means the usual ones of its provider.
ALTER TABLE accounts ADD COLUMN tabs TEXT NOT NULL DEFAULT '';
