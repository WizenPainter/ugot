-- Where calendars come from: an account's own service, a CalDAV server, the Mac, or a link. What signs in there is in the
-- keychain under the key in 'secret', and so is the address of a link, because whoever has it can read the calendar.
-- mails: the service can mail the guests of an event itself.
CREATE TABLE calendar_sources (
  id INTEGER PRIMARY KEY AUTOINCREMENT, origin TEXT NOT NULL, account_id INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
  title TEXT NOT NULL, address TEXT NOT NULL DEFAULT '', username TEXT NOT NULL DEFAULT '', secret TEXT NOT NULL DEFAULT '',
  mails INTEGER NOT NULL DEFAULT 0, checked_at INTEGER, error TEXT
);
-- sync: what the server gave to ask it later for what is new since then. given: the name and colour it had there last, because
-- the user may have chosen others here.
CREATE TABLE calendars (
  id INTEGER PRIMARY KEY AUTOINCREMENT, source_id INTEGER REFERENCES calendar_sources(id) ON DELETE CASCADE,
  origin TEXT NOT NULL, account_id INTEGER REFERENCES accounts(id) ON DELETE CASCADE, remote_id TEXT NOT NULL, name TEXT NOT NULL,
  color INTEGER NOT NULL, writable INTEGER NOT NULL DEFAULT 1, shown INTEGER NOT NULL DEFAULT 1, sync TEXT NOT NULL DEFAULT '', given TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX calendars_remote ON calendars(source_id, remote_id) WHERE source_id IS NOT NULL;
-- first and last: from the start of the first time to the end of the last, moved ones included. ends: the last start by the
-- rule, where that had to be counted. alert: the most minutes before the start that something is due, NULL for no alert.
-- raw: the file as the server has it. dirty != 0: the server does not have this change yet. gone: deleted here, not there yet.
-- tell: the user chose that the service mails the guests about the change that made dirty this number. Kept until it is done,
-- so that a second try does the same. 0: nobody is told.
-- edited: changed here by hand at some time, so that reading the same file again leaves it alone.
CREATE TABLE events (
  id INTEGER PRIMARY KEY AUTOINCREMENT, calendar_id INTEGER NOT NULL REFERENCES calendars(id) ON DELETE CASCADE,
  uid TEXT NOT NULL, remote_id TEXT, etag TEXT NOT NULL DEFAULT '', first INTEGER NOT NULL, last INTEGER NOT NULL, ends INTEGER, alert INTEGER,
  json TEXT NOT NULL, words TEXT NOT NULL, raw TEXT, dirty INTEGER NOT NULL DEFAULT 0, gone INTEGER NOT NULL DEFAULT 0, tell INTEGER NOT NULL DEFAULT 0, edited INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX events_span ON events(last, first, calendar_id, gone);
CREATE INDEX events_uid ON events(uid);
CREATE UNIQUE INDEX events_remote ON events(calendar_id, remote_id) WHERE remote_id IS NOT NULL;
CREATE INDEX events_dirty ON events(calendar_id) WHERE dirty != 0;
CREATE INDEX events_alert ON events(last) WHERE alert IS NOT NULL;
-- Single times of a repeating event that were changed or cancelled, by the start that the rule gave them.
CREATE TABLE event_times (
  event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE, original_start INTEGER NOT NULL,
  json TEXT NOT NULL, remote_id TEXT, etag TEXT NOT NULL DEFAULT '', dirty INTEGER NOT NULL DEFAULT 0, tell INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (event_id, original_start)
) WITHOUT ROWID;
CREATE INDEX event_times_dirty ON event_times(event_id) WHERE dirty != 0;
-- What a mail says about an event. answer: what the user said to it.
CREATE TABLE invitations (message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE, ics TEXT NOT NULL, answer TEXT);
-- There is always one to write into.
INSERT INTO calendars (origin, remote_id, name, color) VALUES ('ugot', '', 'Calendar', 4886754);
