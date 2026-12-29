-- Whether an event is private, its own color, and the clock of its end: 0.1.6 did not read them, and what it stored says nothing
-- about them. They are taken from 'raw' in calendar/known.rs.

-- What was sent of an event while no answer had come, so that Ugot knows its own writing again. Only while a change waits.
ALTER TABLE events ADD COLUMN sent TEXT;
