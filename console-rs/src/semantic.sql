CREATE TABLE IF NOT EXISTS ai_facts (
    fact_id TEXT PRIMARY KEY,
    chat_username TEXT,
    subject TEXT NOT NULL,
    predicate TEXT NOT NULL,
    object TEXT NOT NULL,
    category TEXT NOT NULL,
    confidence REAL NOT NULL,
    status TEXT NOT NULL DEFAULT 'active',
    first_seen_time INTEGER,
    last_seen_time INTEGER,
    source_message_uids TEXT NOT NULL DEFAULT '[]',
    source_chunk_uids TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ai_people_profiles (
    profile_id TEXT PRIMARY KEY,
    chat_username TEXT,
    person_key TEXT NOT NULL,
    display_name TEXT,
    preferences_json TEXT NOT NULL DEFAULT '{}',
    traits_json TEXT NOT NULL DEFAULT '{}',
    evidence_json TEXT NOT NULL DEFAULT '[]',
    confidence REAL NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ai_group_summaries (
    chat_username TEXT PRIMARY KEY,
    chat_display_name TEXT,
    summary TEXT NOT NULL,
    topics_json TEXT NOT NULL DEFAULT '[]',
    open_questions_json TEXT NOT NULL DEFAULT '[]',
    message_count INTEGER NOT NULL DEFAULT 0,
    start_time INTEGER,
    end_time INTEGER,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ai_graph_edges (
    edge_id TEXT PRIMARY KEY,
    chat_username TEXT,
    source_node TEXT NOT NULL,
    relation TEXT NOT NULL,
    target_node TEXT NOT NULL,
    confidence REAL NOT NULL DEFAULT 0,
    evidence_json TEXT NOT NULL DEFAULT '[]',
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ai_memory_extract_runs (
    run_id INTEGER PRIMARY KEY AUTOINCREMENT,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    ok INTEGER NOT NULL DEFAULT 0,
    chat_username TEXT,
    message_count INTEGER NOT NULL DEFAULT 0,
    facts_count INTEGER NOT NULL DEFAULT 0,
    people_count INTEGER NOT NULL DEFAULT 0,
    graph_edges_count INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    details_json TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS ai_memory_review_events (
    event_id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at TEXT NOT NULL,
    kind TEXT NOT NULL,
    item_id TEXT NOT NULL,
    action TEXT NOT NULL,
    before_json TEXT NOT NULL DEFAULT '{}',
    after_json TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX IF NOT EXISTS idx_review_source ON ai_memory_review_events(kind,item_id,event_id);
CREATE INDEX IF NOT EXISTS idx_facts_sender ON ai_facts(chat_username,subject,last_seen_time DESC);

CREATE TABLE IF NOT EXISTS reply_outbox (
    outbox_id TEXT PRIMARY KEY,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    chat_username TEXT,
    chat_display_name TEXT,
    message_uid TEXT,
    source_text TEXT NOT NULL DEFAULT '',
    reply_text TEXT NOT NULL,
    mode TEXT NOT NULL,
    status TEXT NOT NULL,
    error TEXT,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    score INTEGER NOT NULL DEFAULT 0,
    threshold INTEGER NOT NULL DEFAULT 0,
    decision TEXT NOT NULL DEFAULT '',
    trigger TEXT NOT NULL DEFAULT '',
    sent_confirmed INTEGER NOT NULL DEFAULT 0,
    details_json TEXT NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS agent_skills (
    skill_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    skill_type TEXT NOT NULL DEFAULT 'skill_md',
    version TEXT NOT NULL DEFAULT '',
    source TEXT NOT NULL DEFAULT '',
    path TEXT NOT NULL DEFAULT '',
    enabled INTEGER NOT NULL DEFAULT 0,
    permissions_json TEXT NOT NULL DEFAULT '[]',
    config_json TEXT NOT NULL DEFAULT '{}',
    triggers_json TEXT NOT NULL DEFAULT '[]',
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS agent_skill_runs (
    run_id TEXT PRIMARY KEY,
    skill_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    chat_username TEXT,
    chat_display_name TEXT,
    message_uid TEXT,
    status TEXT NOT NULL,
    input_json TEXT NOT NULL DEFAULT '{}',
    output_json TEXT NOT NULL DEFAULT '{}',
    error TEXT,
    elapsed_ms INTEGER NOT NULL DEFAULT 0,
    artifacts_json TEXT NOT NULL DEFAULT '[]'
);

CREATE TABLE IF NOT EXISTS image_understanding_cache (
    cache_key TEXT PRIMARY KEY,
    message_uid TEXT NOT NULL DEFAULT '',
    chat_username TEXT NOT NULL DEFAULT '',
    chat_display_name TEXT NOT NULL DEFAULT '',
    media_path TEXT NOT NULL DEFAULT '',
    media_sha256 TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    prompt_hash TEXT NOT NULL DEFAULT '',
    summary TEXT NOT NULL DEFAULT '',
    details_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_image_chat_date ON image_understanding_cache(chat_username,updated_at DESC);

CREATE TABLE IF NOT EXISTS chat_member_identity_map (
    chat_username TEXT NOT NULL,
    member_username TEXT NOT NULL,
    alias TEXT NOT NULL DEFAULT '',
    group_nickname TEXT NOT NULL DEFAULT '',
    remark TEXT NOT NULL DEFAULT '',
    nickname TEXT NOT NULL DEFAULT '',
    avatar_url TEXT NOT NULL DEFAULT '',
    head_img_md5 TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (chat_username, member_username)
);

CREATE TABLE IF NOT EXISTS ai_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ai_chunks (
    chunk_uid TEXT PRIMARY KEY,
    chat_username TEXT NOT NULL,
    chat_display_name TEXT,
    sender_hint TEXT,
    start_time INTEGER,
    end_time INTEGER,
    type_label TEXT,
    message_count INTEGER NOT NULL DEFAULT 1,
    text TEXT NOT NULL,
    source_json TEXT NOT NULL,
    content_sha256 TEXT NOT NULL,
    indexed_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_ai_chunks_chat_time
    ON ai_chunks(chat_username, end_time DESC);
CREATE INDEX IF NOT EXISTS idx_ai_chunks_type
    ON ai_chunks(type_label);

CREATE TABLE IF NOT EXISTS ai_vectors (
    chunk_uid TEXT PRIMARY KEY,
    dim INTEGER NOT NULL,
    norm REAL NOT NULL,
    vector BLOB NOT NULL,
    FOREIGN KEY(chunk_uid) REFERENCES ai_chunks(chunk_uid) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS ai_indexed_messages (
    message_uid TEXT PRIMARY KEY,
    content_sha256 TEXT NOT NULL,
    chunk_uid TEXT NOT NULL,
    create_time INTEGER,
    indexed_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_ai_indexed_messages_time
    ON ai_indexed_messages(create_time);

CREATE TABLE IF NOT EXISTS ai_index_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    source_memory_db TEXT NOT NULL,
    scanned_messages INTEGER NOT NULL DEFAULT 0,
    indexed_messages INTEGER NOT NULL DEFAULT 0,
    skipped_messages INTEGER NOT NULL DEFAULT 0,
    details_json TEXT NOT NULL DEFAULT '{}'
);
