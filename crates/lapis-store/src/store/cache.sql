-- `owner` has the same meaning as in `schema.sql`.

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
