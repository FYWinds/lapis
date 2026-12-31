-- Whether the songs in the account's own playlists can be played. `state` and
-- `pending` are the numbers of `Availability`.
CREATE TABLE availability (
    owner INTEGER NOT NULL,
    song INTEGER NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    artists TEXT NOT NULL DEFAULT '',
    duration INTEGER NOT NULL DEFAULT 0,
    -- Null until the service has answered for the first time.
    state INTEGER,
    -- Whether that answer was for an address in mainland China.
    mainland INTEGER,
    checked_at INTEGER NOT NULL DEFAULT 0,
    -- A different state that has not been confirmed yet.
    pending INTEGER,
    pending_since INTEGER,
    -- When the last change was found. Null once the user has seen it.
    found_at INTEGER,
    PRIMARY KEY (owner, song)
) WITHOUT ROWID;
