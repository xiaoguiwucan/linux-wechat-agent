-- No triggers into records, decisions, deliveries, or pending replies.
-- Source cursors, a worker lease and group settings survive a restart.
CREATE TABLE IF NOT EXISTS history_settings(
 chat TEXT PRIMARY KEY, enabled INTEGER NOT NULL DEFAULT 0, mode TEXT NOT NULL DEFAULT 'auto',
 interval_seconds INTEGER NOT NULL DEFAULT 60, lookback_days INTEGER NOT NULL DEFAULT 30,
 batch_size INTEGER NOT NULL DEFAULT 300, memory_enabled INTEGER NOT NULL DEFAULT 1,
 archive_chat TEXT NOT NULL DEFAULT '', generation INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS history_runs(
 chat TEXT PRIMARY KEY, state TEXT NOT NULL DEFAULT 'idle', detail TEXT NOT NULL DEFAULT '',
 last_at INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL DEFAULT 0, token TEXT NOT NULL DEFAULT '',
 started_at INTEGER NOT NULL DEFAULT 0, archive_at INTEGER NOT NULL DEFAULT 0,
 desktop_at INTEGER NOT NULL DEFAULT 0, processed INTEGER NOT NULL DEFAULT 0,
 total INTEGER NOT NULL DEFAULT 0, cursor INTEGER NOT NULL DEFAULT 0, anchor TEXT NOT NULL DEFAULT '',
 recovery_seq INTEGER NOT NULL DEFAULT 0, live_seq INTEGER NOT NULL DEFAULT 0,
 sweep_at INTEGER NOT NULL DEFAULT 0, error_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS history_due ON history_runs(next_at);
CREATE TRIGGER IF NOT EXISTS history_reconsider AFTER UPDATE OF status,sender,body,at ON recovery_items
WHEN NEW.status='recovered' AND (OLD.status,OLD.sender,OLD.body,OLD.at) IS NOT (NEW.status,NEW.sender,NEW.body,NEW.at)
BEGIN
 UPDATE history_runs SET recovery_seq=min(recovery_seq,NEW.seq-1) WHERE chat=NEW.chat;
END;
CREATE TABLE IF NOT EXISTS history_items(
 seq INTEGER PRIMARY KEY AUTOINCREMENT, uid TEXT NOT NULL UNIQUE,
 chat TEXT NOT NULL, at INTEGER NOT NULL, sender TEXT NOT NULL, body TEXT NOT NULL,
 kind TEXT NOT NULL, source TEXT NOT NULL, source_key TEXT NOT NULL, digest TEXT NOT NULL,
 verified INTEGER NOT NULL, precision_seconds INTEGER NOT NULL, first_seen INTEGER NOT NULL,
 status TEXT NOT NULL CHECK(status IN ('recovered','review','matched')),reason TEXT NOT NULL,
 match_record_seq INTEGER,match_uid TEXT
);
CREATE INDEX IF NOT EXISTS history_rows ON history_items(chat,seq);
CREATE INDEX IF NOT EXISTS history_recent ON history_items(chat,status,kind,at);
CREATE INDEX IF NOT EXISTS history_page ON history_items(chat,status,seq);
CREATE INDEX IF NOT EXISTS history_fingerprint ON history_items(chat,digest,at);
CREATE INDEX IF NOT EXISTS history_window ON history_items(chat,at);
CREATE INDEX IF NOT EXISTS history_record ON history_items(chat,match_record_seq,source);
CREATE INDEX IF NOT EXISTS history_alias ON history_items(match_uid,source);
CREATE INDEX IF NOT EXISTS history_live ON records(chat,at,kind);
CREATE INDEX IF NOT EXISTS history_live_cursor ON records(chat,kind,seq);
CREATE INDEX IF NOT EXISTS history_time ON history_items(chat,first_seen);
-- Small counters avoid rescanning a large chat on each progress poll.
CREATE TABLE IF NOT EXISTS history_counts(
 chat TEXT PRIMARY KEY,recovered INTEGER NOT NULL DEFAULT 0,matched INTEGER NOT NULL DEFAULT 0,
 review INTEGER NOT NULL DEFAULT 0
);
CREATE TRIGGER IF NOT EXISTS history_counts_add AFTER INSERT ON history_items
BEGIN
 INSERT INTO history_counts(chat,recovered,matched,review)
 VALUES(NEW.chat,NEW.status='recovered',NEW.status='matched',NEW.status='review')
 ON CONFLICT(chat) DO UPDATE SET recovered=recovered+excluded.recovered,
 matched=matched+excluded.matched,review=review+excluded.review;
END;
CREATE TRIGGER IF NOT EXISTS history_counts_change AFTER UPDATE OF status ON history_items
WHEN NEW.status<>OLD.status
BEGIN
 UPDATE history_counts SET recovered=recovered+(NEW.status='recovered')-(OLD.status='recovered'),
 matched=matched+(NEW.status='matched')-(OLD.status='matched'),
 review=review+(NEW.status='review')-(OLD.status='review') WHERE chat=NEW.chat;
END;
CREATE TRIGGER IF NOT EXISTS history_counts_remove AFTER DELETE ON history_items
BEGIN
 UPDATE history_counts SET recovered=recovered-(OLD.status='recovered'),
 matched=matched-(OLD.status='matched'),review=review-(OLD.status='review') WHERE chat=OLD.chat;
END;
