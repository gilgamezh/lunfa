-- Schema 3 (#31): a Link & Sync transfer that has not been imported yet. The phone's
-- one-time history key is kept here (encrypted, like the rest of this file) until the
-- import commits, so a quit or a crash resumes the transfer instead of losing the
-- phone's offer. The encrypted archive itself, once downloaded, is a file next to this
-- database (still encrypted under that key); this row says it is there.
CREATE TABLE history_import (
    -- One transfer per account at a time.
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    backup_key    BLOB NOT NULL CHECK (length(backup_key) = 32),
    -- When the phone offered history: the wait for its upload counts from here.
    offered_at_ms INTEGER NOT NULL CHECK (offered_at_ms >= 0),
    -- Where the phone uploaded the archive; both set, or neither.
    cdn           INTEGER CHECK (cdn >= 0),
    cdn_key       TEXT,
    -- The encrypted archive is saved next to this database.
    downloaded    INTEGER NOT NULL DEFAULT 0 CHECK (downloaded IN (0, 1)),
    -- Runs that started from this row; the transfer gives up after a few.
    attempts      INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    CHECK ((cdn IS NULL) = (cdn_key IS NULL)),
    CHECK (downloaded = 0 OR cdn IS NOT NULL)
) STRICT;
