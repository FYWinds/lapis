-- The songs of a playlist that the user has decided about.
CREATE TABLE reviews (
    owner INTEGER NOT NULL,
    playlist INTEGER NOT NULL,
    song INTEGER NOT NULL,
    verdict INTEGER NOT NULL,
    PRIMARY KEY (owner, playlist, song)
) WITHOUT ROWID;
