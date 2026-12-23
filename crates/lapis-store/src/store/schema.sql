-- `owner` is the ID of an account, or zero if nobody is signed in.
-- Durations are in milliseconds.

CREATE TABLE searches (
    owner INTEGER NOT NULL,
    words TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (owner, words)
) WITHOUT ROWID;

CREATE TABLE episodes (
    owner INTEGER NOT NULL,
    episode INTEGER NOT NULL,
    podcast INTEGER NOT NULL,
    position INTEGER NOT NULL,
    duration INTEGER NOT NULL,
    finished INTEGER NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (owner, episode)
) WITHOUT ROWID;

-- Playback positions in lists. `origin` is JSON.
CREATE TABLE lists (
    owner INTEGER NOT NULL,
    origin TEXT NOT NULL,
    track TEXT NOT NULL,
    number INTEGER NOT NULL,
    count INTEGER NOT NULL,
    position INTEGER NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (owner, origin)
) WITHOUT ROWID;

-- One row for each time something was played. `song` is null for episodes and
-- for files that are not a song of the service.
CREATE TABLE plays (
    owner INTEGER NOT NULL,
    at INTEGER NOT NULL,
    song INTEGER,
    listened INTEGER NOT NULL,
    counts INTEGER NOT NULL
);
CREATE INDEX plays_by_time ON plays (owner, at);

-- Two separate tables, because the position changes constantly and the queue can
-- be large.
CREATE TABLE queues (
    owner INTEGER NOT NULL PRIMARY KEY,
    data BLOB NOT NULL
);
CREATE TABLE queue_positions (
    owner INTEGER NOT NULL PRIMARY KEY,
    position INTEGER NOT NULL
);

-- The state of the collection when the user last saw it.
CREATE TABLE seen (
    owner INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    id INTEGER NOT NULL,
    count INTEGER,
    changed_at INTEGER,
    PRIMARY KEY (owner, kind, id)
) WITHOUT ROWID;

CREATE TABLE layouts (
    owner INTEGER NOT NULL PRIMARY KEY,
    data TEXT NOT NULL
);
