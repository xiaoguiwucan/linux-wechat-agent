-- Store metadata only. Repeated changes to one reconciliation row consume
-- one slot. Its new revision also reaches readers that passed the old seq.
CREATE TABLE IF NOT EXISTS history_changes (
    revision INTEGER PRIMARY KEY AUTOINCREMENT,
    chat TEXT NOT NULL,
    uid TEXT NOT NULL,
    UNIQUE(chat,uid)
);
CREATE INDEX IF NOT EXISTS history_changes_chat_revision ON history_changes(chat,revision);

CREATE TRIGGER IF NOT EXISTS history_changes_insert AFTER INSERT ON history_items
WHEN NEW.status='recovered' AND NEW.kind='text'
BEGIN
    INSERT INTO history_changes(chat,uid) VALUES(NEW.chat,NEW.uid)
    ON CONFLICT(chat,uid) DO UPDATE SET revision=excluded.revision;
END;
CREATE TRIGGER IF NOT EXISTS history_changes_update AFTER UPDATE OF
    uid,chat,at,sender,body,kind,source,status,verified,precision_seconds,source_key ON history_items
WHEN (OLD.status='recovered' AND OLD.kind='text' OR NEW.status='recovered' AND NEW.kind='text')
    AND (OLD.uid,OLD.chat,OLD.at,OLD.sender,OLD.body,OLD.kind,OLD.source,OLD.status,
         OLD.verified,OLD.precision_seconds,OLD.source_key)
        IS NOT (NEW.uid,NEW.chat,NEW.at,NEW.sender,NEW.body,NEW.kind,NEW.source,NEW.status,
                NEW.verified,NEW.precision_seconds,NEW.source_key)
BEGIN
    INSERT INTO history_changes(chat,uid) VALUES(OLD.chat,OLD.uid)
    ON CONFLICT(chat,uid) DO UPDATE SET revision=excluded.revision;
    INSERT INTO history_changes(chat,uid) SELECT NEW.chat,NEW.uid
    WHERE OLD.chat<>NEW.chat OR OLD.uid<>NEW.uid
    ON CONFLICT(chat,uid) DO UPDATE SET revision=excluded.revision;
END;
CREATE TRIGGER IF NOT EXISTS history_changes_delete AFTER DELETE ON history_items
WHEN OLD.status='recovered' AND OLD.kind='text'
BEGIN
    INSERT INTO history_changes(chat,uid) VALUES(OLD.chat,OLD.uid)
    ON CONFLICT(chat,uid) DO UPDATE SET revision=excluded.revision;
END;
-- Support an in-place upgrade from a pre-existing history_items table.
INSERT INTO history_changes(chat,uid) SELECT chat,uid FROM history_items
WHERE status='recovered' AND kind='text'
AND NOT EXISTS(SELECT 1 FROM history_changes);
