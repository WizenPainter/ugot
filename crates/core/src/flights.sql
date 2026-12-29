-- Flights in the calendar. json: the flight, what the user chose for it, and what a data service said last.
CREATE TABLE trips (id INTEGER PRIMARY KEY AUTOINCREMENT, departs INTEGER NOT NULL, json TEXT NOT NULL);
CREATE INDEX trips_departs ON trips(departs);
-- The events of a trip. json: what Ugot wrote into them, so that what the user wrote instead is left alone.
CREATE TABLE trip_events (event_id INTEGER PRIMARY KEY, trip_id INTEGER NOT NULL REFERENCES trips(id) ON DELETE CASCADE, part TEXT NOT NULL, json TEXT NOT NULL, UNIQUE (trip_id, part));
-- Flights that a mail names. last: the day of the last one. declined: the user does not want to be asked about them.
CREATE TABLE flight_mails (message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE, last INTEGER NOT NULL, json TEXT NOT NULL, declined INTEGER NOT NULL DEFAULT 0);
CREATE INDEX flight_mails_last ON flight_mails(last);
