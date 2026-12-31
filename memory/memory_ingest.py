#!/usr/bin/env python3
"""Ingest decrypted WeChat 4.x SQLite shards into a local memory database.

This script only reads decrypted database copies and writes our own SQLite
memory store. It does not touch the original WeChat data directory.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sqlite3
import sys
import time
from contextlib import closing, contextmanager
from datetime import datetime, timezone
from pathlib import Path

try:
    import zstandard as zstd
except ImportError:  # pragma: no cover - handled in runtime message
    zstd = None


MSG_TYPE_MAP = {
    1: "text",
    3: "image",
    34: "voice",
    42: "contact_card",
    43: "video",
    47: "sticker",
    48: "location",
    49: "link_or_file",
    50: "call",
    10000: "system",
    10002: "recall",
}


def split_msg_type(value: int | None) -> tuple[int, int]:
    try:
        msg_type = int(value or 0)
    except (TypeError, ValueError):
        return 0, 0
    if msg_type > 0xFFFFFFFF:
        return msg_type & 0xFFFFFFFF, msg_type >> 32
    return msg_type, 0


def msg_type_label(value: int | None) -> str:
    base, _ = split_msg_type(value)
    return MSG_TYPE_MAP.get(base, f"type_{value or 0}")


def decompress_content(content, compression_type) -> str | None:
    if content is None:
        return None
    if compression_type == 4 and isinstance(content, bytes):
        if zstd is None:
            return None
        try:
            return zstd.ZstdDecompressor().decompress(content).decode("utf-8", errors="replace")
        except Exception:
            return None
    if isinstance(content, bytes):
        try:
            return content.decode("utf-8", errors="replace")
        except UnicodeDecodeError:
            return None
    return str(content)


def content_hash(*parts) -> str:
    h = hashlib.sha256()
    for part in parts:
        if part is None:
            h.update(b"\x00")
        elif isinstance(part, bytes):
            h.update(part)
        else:
            h.update(str(part).encode("utf-8", errors="replace"))
        h.update(b"\x1f")
    return h.hexdigest()


def utc_now_iso() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


@contextmanager
def open_readonly(path: Path):
    with closing(sqlite3.connect(path.absolute().as_uri() + "?mode=ro", uri=True)) as conn:
        conn.execute("PRAGMA trusted_schema=OFF")
        conn.execute("PRAGMA query_only=ON")
        yield conn


def table_exists(conn: sqlite3.Connection, table_name: str) -> bool:
    row = conn.execute(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
        (table_name,),
    ).fetchone()
    return bool(row)


def load_name2id(message_db: Path) -> dict[str, str]:
    with open_readonly(message_db) as conn:
        if not table_exists(conn, "Name2Id"):
            return {}
        return {
            f"Msg_{hashlib.md5(username.encode()).hexdigest()}": username
            for (username,) in conn.execute("SELECT user_name FROM Name2Id")
            if username
        }


def table_columns(conn: sqlite3.Connection, table_name: str) -> list[str]:
    try:
        return [str(row[1]) for row in conn.execute(f"PRAGMA table_info([{table_name}])").fetchall()]
    except sqlite3.Error:
        return []


def _clean_nickname(value: object, member_username: str) -> str:
    if not isinstance(value, str):
        return ""
    name = value.strip()
    if not name or name == member_username or len(name) > 128:
        return ""
    if any(ord(ch) < 32 or ord(ch) == 127 for ch in name):
        return ""
    return name


def load_chatroom_nicknames(contact_db: Path | None) -> dict[str, dict[str, str]]:
    """Read optional per-chat group nicknames from WeChat 4.x contact.db tables.

    Fails closed and returns an empty map when tables or columns are absent or
    use an unsupported binary encoding.
    """
    if not contact_db or not contact_db.exists():
        return {}
    result: dict[str, dict[str, str]] = {}
    room_cols_candidates = ("chat_room_id", "chatroom_username", "room_id", "chatroom", "username")
    member_cols_candidates = ("member_username", "member_id", "user_name", "username", "member")
    nick_cols_candidates = ("group_nickname", "display_name", "room_display_name", "chatroom_nickname", "nick_name", "nickname")

    with open_readonly(contact_db) as conn:
        for tbl in ("chatroom_member", "chatroom_member_info", "chat_room_member"):
            if not table_exists(conn, tbl):
                continue
            cols = {c.lower(): c for c in table_columns(conn, tbl)}
            room_col = next((cols[c] for c in room_cols_candidates if c in cols), None)
            member_col = next((cols[c] for c in member_cols_candidates if c in cols and cols[c] != room_col), None)
            nick_col = next((cols[c] for c in nick_cols_candidates if c in cols), None)
            if not (room_col and member_col and nick_col):
                continue
            try:
                rows = conn.execute(
                    f"SELECT [{room_col}], [{member_col}], [{nick_col}] FROM [{tbl}]"
                ).fetchall()
            except sqlite3.Error:
                continue
            for room_id, member_id, nick in rows:
                if not (isinstance(room_id, str) and isinstance(member_id, str)):
                    continue
                room_id = room_id.strip()
                member_id = member_id.strip()
                cleaned = _clean_nickname(nick, member_id)
                if room_id and member_id and cleaned:
                    result.setdefault(room_id, {})[member_id] = cleaned

        if table_exists(conn, "chat_room"):
            cols = {c.lower(): c for c in table_columns(conn, "chat_room")}
            room_col = next((cols[c] for c in room_cols_candidates if c in cols), None)
            xml_col = next((cols[c] for c in ("ext_buffer", "room_data", "member_xml", "room_info") if c in cols), None)
            if room_col and xml_col:
                try:
                    rows = conn.execute(f"SELECT [{room_col}], [{xml_col}] FROM [chat_room]").fetchall()
                except sqlite3.Error:
                    rows = []
                member_re = re.compile(
                    r'<Member\s+UserName="([^"]+)"[^>]*>.*?<DisplayName>(?:<!\[CDATA\[)?(.*?)(?:\]\]>)?</DisplayName>.*?</Member>',
                    re.S | re.I,
                )
                for room_id, raw in rows:
                    if not isinstance(room_id, str):
                        continue
                    text = decompress_content(raw, None)
                    if not text or "<Member" not in text:
                        continue
                    room_id = room_id.strip()
                    for member_id, nick in member_re.findall(text):
                        member_id = member_id.strip()
                        cleaned = _clean_nickname(nick, member_id)
                        if room_id and member_id and cleaned:
                            result.setdefault(room_id, {}).setdefault(member_id, cleaned)
    return result


def load_contact_names(contact_db: Path | None) -> dict[str, dict[str, str]]:
    if not contact_db or not contact_db.exists():
        return {}
    with open_readonly(contact_db) as conn:
        if not table_exists(conn, "contact"):
            return {}
        rows = conn.execute(
            """
            SELECT username, remark, nick_name, alias, local_type
            FROM contact
            """
        ).fetchall()
    contacts = {}
    for username, remark, nick_name, alias, local_type in rows:
        if not username:
            continue
        display_name = remark or nick_name or alias or username
        contacts[username] = {
            "remark": remark or "",
            "nick_name": nick_name or "",
            "alias": alias or "",
            "display_name": display_name,
            "local_type": local_type,
        }
    return contacts


def load_sessions(session_db: Path | None) -> dict[str, dict]:
    if not session_db or not session_db.exists():
        return {}
    with open_readonly(session_db) as conn:
        if not table_exists(conn, "SessionTable"):
            return {}
        rows = conn.execute(
            """
            SELECT username, type, unread_count, is_hidden, status,
                   last_timestamp, sort_timestamp, last_msg_locald_id,
                   last_msg_type, last_msg_sub_type, last_msg_sender
            FROM SessionTable
            """
        ).fetchall()
    sessions = {}
    for row in rows:
        username = row[0]
        if not username:
            continue
        sessions[username] = {
            "type": row[1],
            "unread_count": row[2],
            "is_hidden": row[3],
            "status": row[4],
            "last_timestamp": row[5],
            "sort_timestamp": row[6],
            "last_msg_local_id": row[7],
            "last_msg_type": row[8],
            "last_msg_sub_type": row[9],
            "last_msg_sender": row[10] or "",
        }
    return sessions


def init_memory_db(conn: sqlite3.Connection) -> None:
    conn.executescript(
        """
        PRAGMA journal_mode=DELETE;
        PRAGMA foreign_keys=ON;

        CREATE TABLE IF NOT EXISTS chats (
            username TEXT PRIMARY KEY,
            display_name TEXT,
            is_group INTEGER NOT NULL DEFAULT 0,
            session_type INTEGER,
            last_timestamp INTEGER,
            sort_timestamp INTEGER,
            message_table TEXT,
            source_message_db TEXT,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS messages (
            message_uid TEXT PRIMARY KEY,
            chat_username TEXT NOT NULL,
            chat_display_name TEXT,
            message_table TEXT NOT NULL,
            source_message_db TEXT NOT NULL,
            local_id INTEGER NOT NULL,
            server_id INTEGER,
            local_type INTEGER,
            base_type INTEGER,
            app_subtype INTEGER,
            type_label TEXT,
            sort_seq INTEGER,
            real_sender_id INTEGER,
            create_time INTEGER,
            status INTEGER,
            upload_status INTEGER,
            download_status INTEGER,
            server_seq INTEGER,
            origin_source INTEGER,
            source TEXT,
            message_content TEXT,
            compress_content TEXT,
            content_sha256 TEXT NOT NULL,
            packed_info_sha256 TEXT,
            ingested_at TEXT NOT NULL,
            FOREIGN KEY(chat_username) REFERENCES chats(username)
        );

        CREATE INDEX IF NOT EXISTS idx_messages_chat_time
            ON messages(chat_username, create_time, local_id);
        CREATE INDEX IF NOT EXISTS idx_messages_type
            ON messages(type_label);
        CREATE INDEX IF NOT EXISTS idx_messages_content_hash
            ON messages(content_sha256);

        CREATE TABLE IF NOT EXISTS message_media (
            message_uid TEXT PRIMARY KEY,
            chat_username TEXT NOT NULL,
            local_id INTEGER NOT NULL,
            media_type TEXT NOT NULL,
            original_md5 TEXT,
            source_path TEXT,
            media_path TEXT,
            thumb_path TEXT,
            mime_type TEXT,
            width INTEGER,
            height INTEGER,
            status TEXT NOT NULL,
            error TEXT,
            updated_at TEXT NOT NULL,
            FOREIGN KEY(message_uid) REFERENCES messages(message_uid)
        );

        CREATE INDEX IF NOT EXISTS idx_message_media_chat
            ON message_media(chat_username, local_id);
        CREATE INDEX IF NOT EXISTS idx_message_media_status
            ON message_media(status);

        CREATE TABLE IF NOT EXISTS history_identity (
            title TEXT PRIMARY KEY, chat_username TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('verified','conflict','missing'))
        );
        CREATE TABLE IF NOT EXISTS history_names (
            chat_username TEXT NOT NULL, member_username TEXT NOT NULL, display_name TEXT NOT NULL,
            PRIMARY KEY(chat_username,member_username)
        );
        CREATE TABLE IF NOT EXISTS ingest_runs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            started_at TEXT NOT NULL,
            finished_at TEXT,
            source_dir TEXT NOT NULL,
            message_count INTEGER NOT NULL DEFAULT 0,
            chat_count INTEGER NOT NULL DEFAULT 0,
            details_json TEXT NOT NULL DEFAULT '{}'
        );
        """
    )


def prune_ingest_runs(conn: sqlite3.Connection, keep: int = 1000) -> int:
    keep = max(100, int(keep or 1000))
    before = conn.execute("SELECT COUNT(*) FROM ingest_runs").fetchone()[0]
    conn.execute(
        """
        DELETE FROM ingest_runs
        WHERE id NOT IN (
            SELECT id FROM ingest_runs
            ORDER BY id DESC
            LIMIT ?
        )
        """,
        (keep,),
    )
    after = conn.execute("SELECT COUNT(*) FROM ingest_runs").fetchone()[0]
    return max(0, int(before or 0) - int(after or 0))


def iter_message_tables(message_db: Path):
    table_to_username = load_name2id(message_db)
    with open_readonly(message_db) as conn:
        rows = conn.execute(
            "SELECT name FROM sqlite_master WHERE type='table' AND name LIKE 'Msg_%' ORDER BY name"
        ).fetchall()
    for (table_name,) in rows:
        if re.fullmatch(r"Msg_[a-fA-F0-9]{32}", table_name):
            yield table_name, table_to_username.get(table_name, "")


def ingest_chat(
    out_conn: sqlite3.Connection,
    chat_username: str,
    table_name: str,
    message_db: Path,
    contacts: dict[str, dict[str, str]],
    sessions: dict[str, dict],
    cutoff: int = 0,
    logical_db: str | None = None,
    room_nicknames: dict[str, str] | None = None,
) -> int:
    origin = logical_db or str(message_db)
    display_name = contacts.get(chat_username, {}).get("display_name") or chat_username or table_name
    session = sessions.get(chat_username, {})
    is_group = 1 if chat_username.endswith("@chatroom") else 0
    now = utc_now_iso()

    out_conn.execute(
        """
        INSERT INTO chats (
            username, display_name, is_group, session_type, last_timestamp,
            sort_timestamp, message_table, source_message_db, updated_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(username) DO UPDATE SET
            display_name=excluded.display_name,
            is_group=excluded.is_group,
            session_type=excluded.session_type,
            last_timestamp=excluded.last_timestamp,
            sort_timestamp=excluded.sort_timestamp,
            message_table=excluded.message_table,
            source_message_db=excluded.source_message_db,
            updated_at=excluded.updated_at
        """,
        (
            chat_username or table_name,
            display_name,
            is_group,
            session.get("type"),
            session.get("last_timestamp"),
            session.get("sort_timestamp"),
            table_name,
            origin,
            now,
        ),
    )

    inserted = 0
    seen_members = set()
    with open_readonly(message_db) as msg_conn:
        rows = msg_conn.execute(
            f"""
            SELECT local_id, server_id, local_type, sort_seq, real_sender_id,
                   create_time, status, upload_status, download_status,
                   server_seq, origin_source, source, message_content,
                   compress_content, packed_info_data, WCDB_CT_message_content
            FROM [{table_name}]
            WHERE create_time >= ?
            ORDER BY create_time, local_id
            """, (cutoff,)
        )
        for row in rows:
            (
                local_id,
                server_id,
                local_type,
                sort_seq,
                real_sender_id,
                create_time,
                status,
                upload_status,
                download_status,
                server_seq,
                origin_source,
                source,
                message_content,
                compress_content,
                packed_info_data,
                content_ct,
            ) = row
            decoded_content = decompress_content(message_content, content_ct)
            decoded_compress = decompress_content(compress_content, None)
            if is_group:
                raw = decoded_content or decoded_compress or ""
                if isinstance(raw, str):
                    prefix = re.match(r"^([a-zA-Z0-9_.@-]{1,192}):(?:\r?\n|<)", raw)
                    author = prefix.group(1) if prefix else ""
                    room_nick = (room_nicknames or {}).get(author, "")
                    display = room_nick or contacts.get(author, {}).get("display_name")
                    if author and author not in seen_members and display and display != author:
                        seen_members.add(author)
                        out_conn.execute(
                            "INSERT INTO history_names VALUES(?,?,?) ON CONFLICT(chat_username, member_username) "
                            "DO UPDATE SET display_name=excluded.display_name",
                            (chat_username, author, display),
                        )
            base_type, app_subtype = split_msg_type(local_type)
            uid = content_hash(chat_username or table_name, table_name, local_id, server_id, create_time)
            body_hash = content_hash(decoded_content, decoded_compress, source, local_type)
            packed_hash = content_hash(packed_info_data) if packed_info_data is not None else None

            before = out_conn.execute(
                "SELECT content_sha256, packed_info_sha256 FROM messages WHERE message_uid=?",
                (uid,),
            ).fetchone()
            out_conn.execute(
                """
                INSERT INTO messages (
                    message_uid, chat_username, chat_display_name, message_table,
                    source_message_db, local_id, server_id, local_type, base_type,
                    app_subtype, type_label, sort_seq, real_sender_id, create_time,
                    status, upload_status, download_status, server_seq, origin_source,
                    source, message_content, compress_content, content_sha256,
                    packed_info_sha256, ingested_at
                )
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(message_uid) DO UPDATE SET
                    chat_display_name=excluded.chat_display_name,
                    source_message_db=excluded.source_message_db,
                    server_id=excluded.server_id,
                    local_type=excluded.local_type,
                    base_type=excluded.base_type,
                    app_subtype=excluded.app_subtype,
                    type_label=excluded.type_label,
                    sort_seq=excluded.sort_seq,
                    real_sender_id=excluded.real_sender_id,
                    create_time=excluded.create_time,
                    status=excluded.status,
                    upload_status=excluded.upload_status,
                    download_status=excluded.download_status,
                    server_seq=excluded.server_seq,
                    origin_source=excluded.origin_source,
                    source=excluded.source,
                    message_content=excluded.message_content,
                    compress_content=excluded.compress_content,
                    content_sha256=excluded.content_sha256,
                    packed_info_sha256=excluded.packed_info_sha256,
                    ingested_at=excluded.ingested_at
                """,
                (
                    uid,
                    chat_username or table_name,
                    display_name,
                    table_name,
                    origin,
                    local_id,
                    server_id,
                    local_type,
                    base_type,
                    app_subtype,
                    msg_type_label(local_type),
                    sort_seq,
                    real_sender_id,
                    create_time,
                    status,
                    upload_status,
                    download_status,
                    server_seq,
                    origin_source,
                    source,
                    decoded_content,
                    decoded_compress,
                    body_hash,
                    packed_hash,
                    now,
                ),
            )
            after_hash = (body_hash, packed_hash)
            if before is None or tuple(before) != after_hash:
                inserted += 1
    return inserted


def resolve_paths(decrypted_dir: Path) -> tuple[list[Path], Path | None, Path | None]:
    message_dir = decrypted_dir / "message"
    message_dbs = sorted(message_dir.glob("message_[0-9]*.db"))
    contact_db = decrypted_dir / "contact" / "contact.db"
    session_db = decrypted_dir / "session" / "session.db"
    return message_dbs, contact_db if contact_db.exists() else None, session_db if session_db.exists() else None


def ingest_memory(decrypted_dir: Path, memory_db: Path, dry_run: bool = False, *,
                  selected_groups: dict[str, tuple[str, int]] | None = None) -> dict:
    root = Path.cwd()
    if not decrypted_dir.is_absolute():
        decrypted_dir = root / decrypted_dir
    if not memory_db.is_absolute():
        memory_db = root / memory_db

    message_dbs, contact_db, session_db = resolve_paths(decrypted_dir)
    if not message_dbs:
        raise RuntimeError(f"No message_N.db files found under {decrypted_dir}")

    contacts = load_contact_names(contact_db)
    chatroom_nicknames = load_chatroom_nicknames(contact_db)
    sessions = load_sessions(session_db)

    # A name is safe only when one chatroom has it and no other session
    # shares it. Pre-bound IDs do not follow a new chat with an old title.
    selected = {}
    identities = {}
    if selected_groups is not None:
        by_title = {}
        for uid, info in contacts.items():
            by_title.setdefault(info["display_name"].strip(), set()).add(uid)
        for title, (binding, days) in selected_groups.items():
            matches = by_title.get(title, set())
            identities[title] = (binding, "conflict" if matches else "missing")
            if len(matches) != 1:
                continue
            uid = next(iter(matches))
            if uid.endswith("@chatroom") and (not binding or binding == uid) and 1 <= days <= 365:
                identities[title] = (uid, "verified")
                selected[uid] = int(time.time()) - 86400 * days

    discovered = []
    for message_db in message_dbs:
        for table_name, chat_username in iter_message_tables(message_db):
            if selected_groups is not None and chat_username not in selected:
                continue
            with open_readonly(message_db) as conn:
                count = conn.execute(f"SELECT COUNT(*) FROM [{table_name}]").fetchone()[0]
            discovered.append(
                {
                    "message_db": str(message_db),
                    "table_name": table_name,
                    "chat_username": chat_username or table_name,
                    "row_count": int(count or 0),
                }
            )

    if dry_run:
        return {"tables": discovered}

    memory_db.parent.mkdir(parents=True, exist_ok=True)
    started_at = utc_now_iso()
    started_mono = time.time()
    with closing(sqlite3.connect(memory_db, timeout=15)) as out_conn, out_conn:
        out_conn.execute("PRAGMA busy_timeout=15000")
        init_memory_db(out_conn)
        out_conn.execute("BEGIN IMMEDIATE")
        if selected_groups is not None:
            available = {m["chat_username"] for m in discovered}
            for title, (uid, state) in identities.items():
                prior = out_conn.execute(
                    "SELECT chat_username FROM history_identity WHERE title=?", (title,)
                ).fetchone()
                # Before the UI pins this room, also protect the very first
                # successful binding. Never switch to a second room by title.
                pinned = selected_groups[title][0] or (prior[0] if prior else "")
                if not pinned:
                    legacy = [
                        row[0]
                        for row in out_conn.execute(
                            "SELECT username FROM chats WHERE trim(display_name)=? AND is_group=1",
                            (title,),
                        ).fetchall()
                    ]
                    if len(legacy) == 1:
                        pinned = legacy[0]
                    elif len(legacy) > 1:
                        selected.pop(uid, None)
                        state = "conflict"
                if state == "verified" and pinned and pinned != uid:
                    selected.pop(uid, None)
                    state = "conflict"
                if state == "verified" and uid not in available:
                    state = "missing"
                out_conn.execute(
                    "INSERT INTO history_identity VALUES(?,?,?) ON CONFLICT(title) DO UPDATE SET "
                    "chat_username=excluded.chat_username,state=excluded.state",
                    (title, uid if state == "verified" else pinned, state),
                )
            discovered = [m for m in discovered if m["chat_username"] in selected]

        # Keep temporary filenames and account paths out of stored diagnostics.
        reports = [{**m, "message_db": "message/" + Path(m["message_db"]).name} for m in discovered] \
            if selected_groups is not None else discovered
        cur = out_conn.execute(
            "INSERT INTO ingest_runs (started_at, source_dir, details_json) VALUES (?, ?, ?)",
            (started_at, "snapshot" if selected_groups is not None else str(decrypted_dir),
             json.dumps({"tables": reports}, ensure_ascii=False)),
        )
        run_id = cur.lastrowid

        total = 0
        for item, report in zip(discovered, reports):
            inserted = ingest_chat(
                out_conn,
                item["chat_username"],
                item["table_name"],
                Path(item["message_db"]),
                contacts,
                sessions,
                selected.get(item["chat_username"], 0),
                report["message_db"],
                chatroom_nicknames.get(item["chat_username"]),
            )
            total += inserted

        chat_count = out_conn.execute("SELECT COUNT(*) FROM chats").fetchone()[0]
        message_count = out_conn.execute("SELECT COUNT(*) FROM messages").fetchone()[0]
        type_rows = out_conn.execute(
            "SELECT type_label, COUNT(*) FROM messages GROUP BY type_label ORDER BY COUNT(*) DESC"
        ).fetchall()
        out_conn.execute(
            """
            UPDATE ingest_runs
            SET finished_at=?, message_count=?, chat_count=?, details_json=?
            WHERE id=?
            """,
            (
                utc_now_iso(),
                message_count,
                chat_count,
                json.dumps(
                    {
                        "tables": reports,
                        "upserted_rows": total,
                        "elapsed_seconds": round(time.time() - started_mono, 3),
                        "type_counts": dict(type_rows),
                    },
                    ensure_ascii=False,
                ),
                run_id,
            ),
        )
        pruned_runs = prune_ingest_runs(out_conn)

    os.chmod(memory_db, 0o600)
    return {
        "memory_db": str(memory_db),
        "chats": chat_count,
        "messages": message_count,
        "matched_groups": len({m["chat_username"] for m in discovered}),
        "changed_rows": total,
        "unverified_groups": len(identities) - len({m["chat_username"] for m in discovered}),
        "pruned_ingest_runs": pruned_runs,
        "type_counts": dict(type_rows),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Ingest decrypted WeChat messages into local memory DB")
    parser.add_argument(
        "--decrypted-dir",
        default="runtime/wechat-decrypt/decrypted",
        help="Directory produced by decrypt_db.py",
    )
    parser.add_argument(
        "--memory-db",
        default="runtime/memory/wechat_memory.sqlite",
        help="Output SQLite memory database",
    )
    parser.add_argument("--dry-run", action="store_true", help="Inspect counts without writing")
    args = parser.parse_args(argv)

    try:
        result = ingest_memory(Path(args.decrypted_dir), Path(args.memory_db), dry_run=args.dry_run)
    except RuntimeError as exc:
        print(f"[ERROR] {exc}", file=sys.stderr)
        return 1
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
