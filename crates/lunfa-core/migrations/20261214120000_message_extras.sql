-- Schema 2 (#32): every kind of message, not only text. Adds what MessageExtras shows:
-- the kind, the quoted message, edits, deletes and mentions, plus whose account this is
-- and the reactions, edits and deletes that arrived before their message.

-- Whose account this file is, so reads can tell our reactions, quotes and mentions.
CREATE TABLE account (
    key   TEXT PRIMARY KEY NOT NULL CHECK (key IN ('me')),
    value TEXT NOT NULL
) STRICT;

ALTER TABLE messages ADD COLUMN kind TEXT NOT NULL DEFAULT 'text'
    CHECK (kind IN ('text', 'sticker', 'group_update', 'call', 'story_reply'));
-- When the author last edited it; body is already the newest text.
ALTER TABLE messages ADD COLUMN edited_at_ms INTEGER CHECK (edited_at_ms >= 0);
-- Deleted for everyone: body is NULL and attachments, mentions and the quote are gone.
ALTER TABLE messages ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1));
-- The message this one replies to, as the reply describes it: (author, sent time) is the
-- quoted message's identity, which may not be on this device. Present iff
-- quote_sent_at_ms is set.
ALTER TABLE messages ADD COLUMN quote_author TEXT;
ALTER TABLE messages ADD COLUMN quote_sent_at_ms INTEGER CHECK (quote_sent_at_ms >= 0);
ALTER TABLE messages ADD COLUMN quote_text TEXT;
ALTER TABLE messages ADD COLUMN quote_has_attachments INTEGER NOT NULL DEFAULT 0
    CHECK (quote_has_attachments IN (0, 1));

-- @mentions in a message's body, by UTF-16 range (as Signal sends them).
CREATE TABLE mentions (
    message   INTEGER NOT NULL REFERENCES messages (seq) ON DELETE CASCADE,
    start     INTEGER NOT NULL CHECK (start >= 0),
    length    INTEGER NOT NULL CHECK (length >= 0),
    recipient TEXT NOT NULL,
    PRIMARY KEY (message, start)
) STRICT, WITHOUT ROWID;

-- Reactions, edits and deletes whose message is not saved yet (SPEC.md, Receiving). Applied
-- and removed when the message is saved.
CREATE TABLE pending_changes (
    -- The message id the change is for.
    target         TEXT NOT NULL,
    kind           TEXT NOT NULL CHECK (kind IN ('reaction', 'edit', 'delete')),
    author         TEXT NOT NULL,
    sent_at_ms     INTEGER NOT NULL CHECK (sent_at_ms >= 0),
    -- Reactions: the emoji, '' for a removal. Edits: the new text.
    payload        TEXT,
    -- Edits: the new mentions, as JSON [[start, length, recipient], ...].
    mentions       TEXT,
    -- Our clock, so changes for messages that never come can be dropped later.
    received_at_ms INTEGER NOT NULL CHECK (received_at_ms >= 0),
    PRIMARY KEY (target, kind, author, sent_at_ms)
) STRICT, WITHOUT ROWID;
