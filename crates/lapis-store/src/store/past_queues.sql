-- Queues that were replaced by another one. `origin` and `track` are JSON. The
-- large column is last, so that the others can be read without it.
CREATE TABLE past_queues (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    owner INTEGER NOT NULL,
    origin TEXT NOT NULL,
    name TEXT NOT NULL,
    track TEXT NOT NULL,
    number INTEGER NOT NULL,
    count INTEGER NOT NULL,
    heartbeat INTEGER NOT NULL,
    position INTEGER NOT NULL,
    at INTEGER NOT NULL,
    data BLOB NOT NULL
);
