-- Local desktop records are a separate source. Do not modify the historical
-- archive or let these rows trigger its new-message detector.
PRAGMA journal_mode=WAL;
PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS chats (
    username TEXT PRIMARY KEY, display_name TEXT NOT NULL, is_group INTEGER NOT NULL DEFAULT 1,
    session_type INTEGER, last_timestamp INTEGER, sort_timestamp INTEGER, message_table TEXT,
    source_message_db TEXT, updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_members (
    chat_username TEXT NOT NULL REFERENCES chats(username), member_username TEXT NOT NULL,
    display_name TEXT NOT NULL, group_nickname TEXT NOT NULL,
    PRIMARY KEY (chat_username, member_username)
);
CREATE TABLE IF NOT EXISTS messages (
    message_uid TEXT PRIMARY KEY, chat_username TEXT NOT NULL REFERENCES chats(username),
    chat_display_name TEXT, message_table TEXT NOT NULL, source_message_db TEXT NOT NULL,
    local_id INTEGER NOT NULL, server_id INTEGER, local_type INTEGER, base_type INTEGER,
    app_subtype INTEGER, type_label TEXT, sort_seq INTEGER, real_sender_id INTEGER, create_time INTEGER,
    status INTEGER, upload_status INTEGER, download_status INTEGER, server_seq INTEGER,
    origin_source INTEGER, source TEXT, message_content TEXT, compress_content TEXT,
    content_sha256 TEXT NOT NULL, packed_info_sha256 TEXT, ingested_at TEXT NOT NULL,
    sender_display_name TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS messages_chat_time ON messages(chat_username,create_time,local_id);
CREATE INDEX IF NOT EXISTS messages_expiry ON messages(create_time);
CREATE INDEX IF NOT EXISTS messages_chat ON messages(chat_username);
CREATE TABLE IF NOT EXISTS message_media (
    message_uid TEXT PRIMARY KEY REFERENCES messages(message_uid), chat_username TEXT NOT NULL,
    local_id INTEGER NOT NULL, media_type TEXT NOT NULL, original_md5 TEXT, source_path TEXT,
    media_path TEXT, thumb_path TEXT, mime_type TEXT, width INTEGER, height INTEGER,
    status TEXT NOT NULL, error TEXT, updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS media_chat_time ON message_media(chat_username,local_id);
CREATE TABLE IF NOT EXISTS workspace_progress (
    chat TEXT PRIMARY KEY, seq INTEGER NOT NULL, roster TEXT NOT NULL, active INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS workspace_recovery_progress (
    chat TEXT PRIMARY KEY, seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS workspace_retention (
    chat TEXT PRIMARY KEY, days INTEGER NOT NULL CHECK(days BETWEEN 31 AND 365)
);
-- Historical text enters only the local memory projection. Keep a separate
-- cursor because inbound records, reconciliation and retention change on
-- different schedules, including while the group is quiet.
CREATE TABLE IF NOT EXISTS workspace_history (
    chat TEXT PRIMARY KEY REFERENCES chats(username), archive_chat TEXT NOT NULL,
    enabled INTEGER NOT NULL, revision INTEGER NOT NULL, days INTEGER NOT NULL,
    roster TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workspace_history_hold (
    uid TEXT PRIMARY KEY, chat TEXT NOT NULL, live_seq INTEGER NOT NULL,
    UNIQUE(chat, live_seq)
);
CREATE INDEX IF NOT EXISTS messages_projection ON messages(chat_username,message_table,create_time);
-- Retractions must also reach derived search results. SQLite may immediately
-- reuse the rowid of a deleted last row; mark the old high-water boundary.
CREATE TABLE IF NOT EXISTS workspace_retracted (
    revision INTEGER PRIMARY KEY AUTOINCREMENT, uid TEXT NOT NULL UNIQUE,
    restart_at INTEGER
);
CREATE TRIGGER IF NOT EXISTS workspace_retract AFTER DELETE ON messages
WHEN OLD.message_table IN ('history_items','recovery_items')
BEGIN
    INSERT INTO workspace_retracted(uid,restart_at)
    VALUES(OLD.message_uid,CASE WHEN OLD.rowid > COALESCE((SELECT MAX(rowid) FROM messages),0)
        THEN OLD.rowid END)
    ON CONFLICT(uid) DO UPDATE SET revision=excluded.revision,
      restart_at=coalesce(min(workspace_retracted.restart_at,excluded.restart_at),
                          workspace_retracted.restart_at,excluded.restart_at);
END;
