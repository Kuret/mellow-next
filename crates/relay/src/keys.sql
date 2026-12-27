-- Cards are sealed by the client. A card cannot move to another device
-- and never contains a device's private identity or a sync credential.
ALTER TABLE admissions ADD COLUMN card TEXT CHECK (length(card) BETWEEN 56 AND 3800);
ALTER TABLE admissions ADD COLUMN retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0,1));
CREATE UNIQUE INDEX one_card ON admissions(card) WHERE card IS NOT NULL;

-- Only the newest package is needed. It carries the previous transport
-- keys for survivors that missed one or more revocations while offline.
CREATE TABLE delivery (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    number INTEGER NOT NULL CHECK (number BETWEEN 1 AND 256),
    stamp TEXT NOT NULL,
    author TEXT NOT NULL REFERENCES admissions(device),
    target TEXT NOT NULL REFERENCES admissions(device),
    sealed TEXT NOT NULL CHECK (length(sealed) BETWEEN 56 AND 96256)
) STRICT;
PRAGMA user_version = 5;
