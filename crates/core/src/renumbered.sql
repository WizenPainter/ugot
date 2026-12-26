-- lost_at: when the server began the folder anew with other numbers, for as long as that matters. Some servers fill it
-- only bit by bit. known_to: what the server got before is not news, even if it turns up later.
-- looks: complete looks since then that found nothing more, the last one at looked_at with so many still missing.
-- absent: Proton Mail Bridge does not list the folder just now. validity: the UIDVALIDITY of uid, for folders that are not read.
-- traced: 1 when the message at uid was only found by its id, which another may have too, 2 when that was after an erasure.
-- erasing: the server was asked to erase it for good, and whether it did is not known.
ALTER TABLE folders ADD COLUMN lost_at INTEGER;
ALTER TABLE folders ADD COLUMN known_to INTEGER NOT NULL DEFAULT 0;
ALTER TABLE folders ADD COLUMN looks INTEGER NOT NULL DEFAULT 0;
ALTER TABLE folders ADD COLUMN looked_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE folders ADD COLUMN missing INTEGER NOT NULL DEFAULT -1;
ALTER TABLE folders ADD COLUMN absent INTEGER NOT NULL DEFAULT 0;
ALTER TABLE messages ADD COLUMN validity INTEGER;
ALTER TABLE messages ADD COLUMN traced INTEGER NOT NULL DEFAULT 0;
ALTER TABLE messages ADD COLUMN erasing INTEGER NOT NULL DEFAULT 0;
