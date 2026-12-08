-- Lunfa's app database, schema 1 (#28): what M1 needs to show chats and messages from
-- disk. One file per account, encrypted with SQLCipher (src/db.rs). Later milestones add
-- their tables in new migrations; a released migration is never edited.
--
-- Ids are the core's opaque strings (src/chat.rs): chat and message ids, and recipient ids
-- such as "aci:<uuid>". Never phone numbers. Times are ms since the Unix epoch.
-- STRICT tables, so SQLite checks every column's type.

-- People and groups we can show a name for: senders in groups, and chat titles.
CREATE TABLE recipients (
    id   TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL
) STRICT;

CREATE TABLE chats (
    id               TEXT PRIMARY KEY NOT NULL,
    kind             TEXT NOT NULL CHECK (kind IN ('direct', 'group', 'note_to_self')),
    title            TEXT NOT NULL,
    -- Sorts the chat list.
    last_activity_ms INTEGER NOT NULL DEFAULT 0 CHECK (last_activity_ms >= 0),
    -- The newest message read here; only moves forward. Replaces read-marks.sqlite.
    -- Unread counts are counted from it (messages_by_chat), not stored, so they can't drift.
    read_up_to_ms    INTEGER NOT NULL DEFAULT 0 CHECK (read_up_to_ms >= 0)
) STRICT;

CREATE INDEX chats_by_activity ON chats (last_activity_ms DESC);

CREATE TABLE messages (
    -- Internal row number: the full-text index, reactions and attachments point at it.
    seq            INTEGER PRIMARY KEY,
    id             TEXT NOT NULL UNIQUE,
    chat           TEXT NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
    -- Who sent it, ourselves included (a recipient id).
    author         TEXT NOT NULL,
    from_me        INTEGER NOT NULL CHECK (from_me IN (0, 1)),
    -- The sender's clock.
    sent_at_ms     INTEGER NOT NULL CHECK (sent_at_ms >= 0),
    -- Our clock, when this device got it (or imported it).
    received_at_ms INTEGER NOT NULL CHECK (received_at_ms >= 0),
    -- NULL when the message has no text (an attachment only, say).
    body           TEXT,
    -- How far one of our messages got; always NULL for messages from others. NULL is
    -- also allowed for ours, because imported history may not say.
    status         TEXT CHECK (status IN ('sending', 'sent', 'delivered', 'read', 'failed')),
    CHECK (from_me = 1 OR status IS NULL),
    -- A message's identity (SPEC.md, "Merge, never duplicate"): imports fill gaps only.
    UNIQUE (author, sent_at_ms)
) STRICT;

-- Timeline pages, and unread counts (from_me = 0 AND sent_at_ms > read_up_to_ms).
CREATE INDEX messages_by_chat ON messages (chat, sent_at_ms, seq);

-- One reaction per person per message, as in Signal: a new one replaces the old.
CREATE TABLE reactions (
    message    INTEGER NOT NULL REFERENCES messages (seq) ON DELETE CASCADE,
    author     TEXT NOT NULL,
    emoji      TEXT NOT NULL,
    sent_at_ms INTEGER NOT NULL CHECK (sent_at_ms >= 0),
    PRIMARY KEY (message, author)
) STRICT, WITHOUT ROWID;

-- Attachments as Signal describes them (#61). Where downloaded bytes are kept, encrypted,
-- is decided with #61 and #32; this table only says what exists and its state.
CREATE TABLE attachments (
    message      INTEGER NOT NULL REFERENCES messages (seq) ON DELETE CASCADE,
    -- Order within the message.
    position     INTEGER NOT NULL CHECK (position >= 0),
    content_type TEXT NOT NULL,
    size_bytes   INTEGER NOT NULL CHECK (size_bytes >= 0),
    width        INTEGER CHECK (width > 0),
    height       INTEGER CHECK (height > 0),
    blurhash     TEXT,
    -- Only for files; never kept for images or voice notes (#61).
    file_name    TEXT,
    voice_note   INTEGER NOT NULL DEFAULT 0 CHECK (voice_note IN (0, 1)),
    state        TEXT NOT NULL DEFAULT 'not_downloaded'
                 CHECK (state IN ('not_downloaded', 'downloading', 'ready', 'failed')),
    -- Signal's AttachmentPointer (protobuf), to download it later. It holds the
    -- attachment's key, which is one reason this file is encrypted.
    pointer      BLOB,
    PRIMARY KEY (message, position)
) STRICT;

-- Full-text search over message text (#42 builds on it). An external-content index: the
-- text is stored once, in messages. remove_diacritics 2 makes "cancion" find "canción".
CREATE VIRTUAL TABLE messages_fts USING fts5 (
    body,
    content = 'messages',
    content_rowid = 'seq',
    tokenize = 'unicode61 remove_diacritics 2'
);

-- Keep the index in step with messages (the SQLite FTS5 documentation's recipe).
CREATE TRIGGER messages_fts_insert AFTER INSERT ON messages
WHEN new.body IS NOT NULL BEGIN
    INSERT INTO messages_fts (rowid, body) VALUES (new.seq, new.body);
END;

CREATE TRIGGER messages_fts_delete AFTER DELETE ON messages
WHEN old.body IS NOT NULL BEGIN
    INSERT INTO messages_fts (messages_fts, rowid, body) VALUES ('delete', old.seq, old.body);
END;

CREATE TRIGGER messages_fts_update AFTER UPDATE OF body ON messages BEGIN
    INSERT INTO messages_fts (messages_fts, rowid, body)
        SELECT 'delete', old.seq, old.body WHERE old.body IS NOT NULL;
    INSERT INTO messages_fts (rowid, body)
        SELECT new.seq, new.body WHERE new.body IS NOT NULL;
END;
