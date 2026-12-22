-- `owner` is the number of an account, or zero for when nobody is signed in.
-- Lengths of time are milliseconds.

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

-- Where lists were left. `origin` is JSON.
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

-- One row each time something was listened to. `song` is null for
-- episodes and for files that are no song of the service.
CREATE TABLE plays (
    owner INTEGER NOT NULL,
    at INTEGER NOT NULL,
    song INTEGER,
    listened INTEGER NOT NULL,
    counts INTEGER NOT NULL
);
CREATE INDEX plays_by_time ON plays (owner, at);

-- Apart from each other, because the position changes all the time and the queue
-- can be large.
CREATE TABLE queues (
    owner INTEGER NOT NULL PRIMARY KEY,
    data BLOB NOT NULL
);
CREATE TABLE queue_positions (
    owner INTEGER NOT NULL PRIMARY KEY,
    position INTEGER NOT NULL
);

-- The collection as the user last saw it.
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

CREATE TABLE cache (
    id INTEGER PRIMARY KEY,
    owner INTEGER NOT NULL,
    key TEXT NOT NULL,
    data BLOB NOT NULL,
    size INTEGER NOT NULL,
    saved_at INTEGER NOT NULL,
    used_at INTEGER NOT NULL,
    UNIQUE (owner, key)
);
CREATE INDEX cache_by_use ON cache (used_at, size);
