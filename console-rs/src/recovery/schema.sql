-- Recovery is deliberately separate from records, decisions and the outbox.
-- No recovery or review action can turn historical text into a live event.
CREATE TABLE IF NOT EXISTS recovery_cursor(
  chat TEXT PRIMARY KEY, last_online INTEGER NOT NULL DEFAULT 0,
  last_scan INTEGER NOT NULL DEFAULT 0, cursor_at INTEGER NOT NULL DEFAULT 0,
  cursor_uid TEXT NOT NULL DEFAULT '', last_error TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS recovery_items(
  seq INTEGER PRIMARY KEY AUTOINCREMENT, uid TEXT NOT NULL UNIQUE,
  chat TEXT NOT NULL, at INTEGER NOT NULL, sender TEXT NOT NULL, body TEXT NOT NULL,
  kind TEXT NOT NULL CHECK(kind IN ('text','image')),
  source TEXT NOT NULL, evidence TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('review','recovered')),
  mention INTEGER NOT NULL, clock TEXT NOT NULL, created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS recovery_history ON recovery_items(chat,seq);
CREATE INDEX IF NOT EXISTS recovery_match ON recovery_items(chat,at,kind);
CREATE INDEX IF NOT EXISTS recovery_retention ON recovery_items(created_at);
-- A preview is evidence of authorship only. Until a matching local photo
-- has been verified it is not a receipt, even if a previous build said so.
CREATE TABLE IF NOT EXISTS recovery_photo_receipts(
  uid TEXT PRIMARY KEY, chat TEXT NOT NULL, sender TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS recovery_drop_photo AFTER DELETE ON recovery_items
WHEN OLD.kind='image' BEGIN
  DELETE FROM recovery_photo_receipts WHERE uid=OLD.uid;
END;
UPDATE recovery_items AS r SET status='review'
 WHERE kind='image' AND status='recovered' AND evidence IN ('preview_tail','archive_member')
 AND NOT EXISTS(SELECT 1 FROM recovery_photo_receipts p WHERE p.uid=r.uid
                AND p.chat=r.chat AND p.sender=r.sender AND p.at=r.at);
