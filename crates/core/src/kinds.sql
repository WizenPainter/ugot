-- What a folder of the user is, where one account has several kinds. Proton Mail has folders, of which a message is in one,
-- and labels, of which it can have many wherever it is. 'closed' takes no mail. '' is a folder, or a label where accounts.labels says that all are.
ALTER TABLE folders ADD COLUMN kind TEXT NOT NULL DEFAULT '';
