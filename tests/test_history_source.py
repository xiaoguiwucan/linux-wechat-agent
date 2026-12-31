"""Exercise the export/staging boundary exclusively on synthetic SQLite files."""
import json
import shutil
import sqlite3
import sys
import tempfile
import time
import unittest
from contextlib import closing
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "memory"))
import history_source
import memory_ingest
import sync_worker


class GroupHistory(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.rt = self.root / "runtime"
        self.source = self.rt / "memory" / "source"
        self.messages = self.source / "message" / "message_0.db"
        self.contacts = self.source / "contact" / "contact.db"
        self.workspace = self.rt / "workspace" / "workspace.sqlite3"
        self.workspace.parent.mkdir(parents=True)
        self.now = int(time.time())
        with closing(sqlite3.connect(self.workspace)) as db, db:
            db.executescript("""
                CREATE TABLE history_settings(chat TEXT,enabled,mode TEXT,archive_chat TEXT,lookback_days);
                INSERT INTO history_settings VALUES('演练一群',1,'auto','',30);
                INSERT INTO history_settings VALUES('演练二群',0,'auto','',30);
                INSERT INTO history_settings VALUES('演练三群',1,'desktop','',30);
            """)
        self.args = sync_worker.resolve_args(sync_worker.parse_args([
            "--runtime-dir", str(self.rt), "--status-file", str(self.rt / "memory/sync_status.json"),
            "--memory-db", str(self.rt / "memory/wechat_memory.sqlite"),
            "--source-db-dir", str(self.root / "local/PLEASE_SET_WECHAT_ACCOUNT_DIR/db_storage"),
            "--keys-file", str(self.root / "NO_CREDENTIALS"),
        ]))

    def populate(self):
        self.messages.parent.mkdir(parents=True)
        self.contacts.parent.mkdir(parents=True)
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("CREATE TABLE contact(username,remark,nick_name,alias,local_type)")
            db.executemany("INSERT INTO contact VALUES(?,NULL,?,NULL,1)", [
                ("a@chatroom", "演练一群"), ("b@chatroom", "演练二群"), ("c@chatroom", "演练三群"),
                ("member1", "小甲"), ("friend", "私人会话"),
            ])
        with closing(sqlite3.connect(self.messages)) as db, db:
            db.execute("CREATE TABLE Name2Id(user_name)")
            db.executemany("INSERT INTO Name2Id VALUES(?)", [(name,) for name in [
                "a@chatroom", "b@chatroom", "c@chatroom", "friend"
            ]])
        self.names = {v: k for k, v in memory_ingest.load_name2id(self.messages).items()}
        with closing(sqlite3.connect(self.messages)) as db, db:
            for table in self.names.values():
                db.execute(f"""CREATE TABLE [{table}](local_id,server_id,local_type,sort_seq,
                 real_sender_id,create_time,status,upload_status,download_status,server_seq,
                 origin_source,source,message_content,compress_content,packed_info_data,WCDB_CT_message_content)""")
                db.execute(f"INSERT INTO [{table}] VALUES(1,11,1,1,2,?,0,0,0,1,0,'',?,NULL,NULL,0)",
                           (self.now, "member1:\n@演练机器人 旧问题"))
                db.execute(f"INSERT INTO [{table}] VALUES(2,12,1,1,2,?,0,0,0,1,0,'',?,NULL,NULL,0)",
                           (self.now - 32 * 86400, "member1:\n较早的文字"))

    def step(self):
        status = sync_worker.run_once(self.args)
        sync_worker.write_json(self.args.status_file, status)
        self.assertNotIn(str(self.root), json.dumps(status))
        return status

    def query(self, sql):
        with closing(sqlite3.connect(self.args.memory_db)) as db:
            return db.execute(sql).fetchall()

    def test_unconfigured_encrypted_input_does_not_call_an_adapter_or_report_success(self):
        self.assertEqual(self.step()["state"], "waiting_for_account")
        f = self.root / "local" / "owner" / "db_storage" / "message"
        f.mkdir(parents=True)
        (f / "message_0.db").write_bytes(b"not a readable source")
        res = self.step()
        self.assertFalse(res["ok"])
        self.assertEqual(res["state"], "waiting_for_access")
        self.assertFalse(self.args.memory_db.exists())
        (self.root / "local" / "another" / "db_storage" / "message").mkdir(parents=True)
        self.assertEqual(self.step()["state"], "ambiguous_account")

    def test_approved_group_only_and_incremental_reconciliation(self):
        self.populate()
        before = self.messages.read_bytes()
        one = self.step()
        self.assertTrue(one["ok"], one)
        self.assertEqual(one["ingest"]["messages"], 1)
        self.assertEqual(self.query("SELECT display_name FROM chats"), [("演练一群",)])
        self.assertEqual(self.query("SELECT display_name FROM history_names"), [("小甲",)])
        self.assertTrue(self.step()["unchanged"])
        self.assertEqual(self.query("SELECT count(*) FROM ingest_runs"), [(1,)])
        self.assertEqual(before, self.messages.read_bytes())
        with closing(sqlite3.connect(self.workspace)) as db, db:
            db.execute("UPDATE history_settings SET lookback_days=60 WHERE chat='演练一群'")
        self.assertEqual(self.step()["ingest"]["messages"], 2)
        self.assertEqual(self.query("SELECT count(DISTINCT message_uid) FROM messages"), [(2,)])
        self.assertEqual(list((self.rt / "wechat-decrypt" / "staging").iterdir()), [])

    def test_source_changed_while_copying_preserves_last_good_archive(self):
        self.populate()
        self.assertTrue(self.step()["ok"])
        self.args.force_refresh = True
        old = shutil.copyfileobj
        def mutation(src, dest, **kwargs):
            old(src, dest, **kwargs)
            self.messages.touch()
            if str(dest.name).endswith("message_0.db"):
                with self.messages.open("ab") as f:
                    f.write(b"changed")
        with patch.object(history_source.shutil, "copyfileobj", mutation):
            self.assertEqual(self.step()["state"], "snapshot_changed")
        self.assertEqual(self.query("SELECT count(*) FROM ingest_runs"), [(1,)])
        self.assertEqual(self.query("SELECT count(*) FROM messages"), [(1,)])

    def test_collision_or_mismatched_binding_cannot_switch_to_another_chat(self):
        self.populate()
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("UPDATE contact SET nick_name='演练一群' WHERE username='friend'")
        self.assertEqual(self.step()["ingest"]["messages"], 0)
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("DELETE FROM contact WHERE username='friend'")
        with closing(sqlite3.connect(self.workspace)) as db, db:
            db.execute("UPDATE history_settings SET archive_chat='other@chatroom'")
        self.assertEqual(self.step()["ingest"]["messages"], 0)
        with closing(sqlite3.connect(self.workspace)) as db, db:
            db.execute("UPDATE history_settings SET enabled=0")
        self.assertEqual(self.step()["state"], "disabled")

    def test_fresh_conflict_cannot_resurrect_stale_identity_or_follow_a_renamed_group(self):
        self.populate()
        self.assertEqual(self.step()["state"], "ready")
        sql = "SELECT chat_username,state FROM history_identity WHERE title='演练一群'"
        self.assertEqual(self.query(sql), [("a@chatroom", "verified")])
        with closing(sqlite3.connect(self.workspace)) as db, db:
            db.execute("UPDATE history_settings SET archive_chat='a@chatroom' WHERE chat='演练一群'")
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("UPDATE contact SET nick_name='演练一群' WHERE username='friend'")
        self.assertEqual(self.step()["state"], "identity_pending")
        self.assertEqual(self.query(sql), [("a@chatroom", "conflict")])
        self.assertTrue(self.step()["unchanged"])
        self.assertEqual(self.step()["state"], "identity_pending")
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("DELETE FROM contact WHERE username='friend'")
            db.execute("UPDATE contact SET nick_name='其他名称' WHERE username='a@chatroom'")
        self.assertEqual(self.step()["state"], "identity_pending")
        self.assertEqual(self.query(sql), [("a@chatroom", "missing")])
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("UPDATE contact SET nick_name='演练一群' WHERE username='b@chatroom'")
        self.assertEqual(self.step()["ingest"]["matched_groups"], 0)
        self.assertEqual(self.query(sql), [("a@chatroom", "conflict")])
        self.assertEqual(self.query("SELECT DISTINCT chat_username FROM messages"), [("a@chatroom",)])
        self.assertEqual(self.query("SELECT DISTINCT source_message_db FROM messages"), [("message/message_0.db",)])
        self.assertNotIn(str(self.root), str(self.query("SELECT source_dir, details_json FROM ingest_runs")))
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("UPDATE contact SET nick_name='演练二群' WHERE username='b@chatroom'")
            db.execute("UPDATE contact SET nick_name='演练一群' WHERE username='a@chatroom'")
        self.assertEqual(self.step()["state"], "ready")
        self.assertEqual(self.query(sql), [("a@chatroom", "verified")])

    def test_independent_groups_when_only_one_is_ambiguous(self):
        self.populate()
        with closing(sqlite3.connect(self.workspace)) as db, db:
            db.execute("UPDATE history_settings SET enabled=1 WHERE chat='演练二群'")
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("UPDATE contact SET nick_name='演练一群' WHERE username='friend'")
        result = self.step()
        self.assertEqual(result["ingest"]["matched_groups"], 1)
        self.assertEqual(result["ingest"]["unverified_groups"], 1)
        self.assertEqual(self.query("SELECT title,state FROM history_identity ORDER BY title"),
                         [("演练一群", "conflict"), ("演练二群", "verified")])
        self.assertEqual(self.query("SELECT DISTINCT chat_username FROM messages"), [("b@chatroom",)])

    def seed_legacy_archive(self, chats, messages):
        self.args.memory_db.parent.mkdir(parents=True, exist_ok=True)
        with closing(sqlite3.connect(self.args.memory_db)) as db, db:
            db.executescript("""
                CREATE TABLE chats (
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
                CREATE TABLE messages (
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
            """)
            db.executemany(
                "INSERT INTO chats VALUES(?,?,1,NULL,NULL,NULL,?,?,?)",
                chats,
            )
            db.executemany(
                """INSERT INTO messages (
                    message_uid, chat_username, chat_display_name, message_table,
                    source_message_db, local_id, server_id, local_type, base_type,
                    app_subtype, type_label, create_time, message_content,
                    content_sha256, ingested_at
                ) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)""",
                messages,
            )
        self.assertEqual(
            self.query("SELECT name FROM sqlite_master WHERE type='table' AND name='history_identity'"),
            [],
        )

    def test_legacy_archive_blocks_renamed_group_and_preserves_original_binding(self):
        self.populate()
        legacy_msg = (
            "legacy-1", "a@chatroom", "演练一群", "Msg_old", "message/message_0.db",
            1, 1, 1, 1, 0, "text", self.now - 10, "member1:\n旧归档消息",
            "hash-legacy-1", "2025-01-01T00:00:00+00:00",
        )
        self.seed_legacy_archive(
            [("a@chatroom", "演练一群", "Msg_old", "message/message_0.db", "2025-01-01T00:00:00+00:00")],
            [legacy_msg],
        )
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("UPDATE contact SET nick_name='原群已改名' WHERE username='a@chatroom'")
            db.execute("UPDATE contact SET nick_name='演练一群' WHERE username='b@chatroom'")
        res = self.step()
        self.assertEqual(res["state"], "identity_pending")
        self.assertEqual(res["ingest"]["matched_groups"], 0)
        self.assertEqual(res["ingest"]["unverified_groups"], 1)
        sql = "SELECT chat_username,state FROM history_identity WHERE title='演练一群'"
        self.assertEqual(self.query(sql), [("a@chatroom", "conflict")])
        self.assertEqual(self.query("SELECT chat_username,message_uid FROM messages"), [("a@chatroom", "legacy-1")])

        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("UPDATE contact SET nick_name='演练二群' WHERE username='b@chatroom'")
            db.execute("UPDATE contact SET nick_name='演练一群' WHERE username='a@chatroom'")
        res = self.step()
        self.assertEqual(res["state"], "ready")
        self.assertEqual(self.query(sql), [("a@chatroom", "verified")])
        self.assertEqual(self.query("SELECT DISTINCT chat_username FROM messages"), [("a@chatroom",)])

    def test_legacy_archive_same_group_missing_and_duplicate_titles(self):
        self.populate()
        legacy_msg = (
            "legacy-1", "a@chatroom", "演练一群", "Msg_old", "message/message_0.db",
            1, 1, 1, 1, 0, "text", self.now - 10, "member1:\n旧归档消息",
            "hash-legacy-1", "2025-01-01T00:00:00+00:00",
        )
        # Direct upgrade when the original group matches.
        self.seed_legacy_archive(
            [("a@chatroom", " 演练一群 ", "Msg_old", "message/message_0.db", "2025-01-01T00:00:00+00:00")],
            [legacy_msg],
        )
        res = self.step()
        self.assertEqual(res["state"], "ready")
        sql = "SELECT chat_username,state FROM history_identity WHERE title='演练一群'"
        self.assertEqual(self.query(sql), [("a@chatroom", "verified")])
        self.assertEqual(self.query("SELECT count(*) FROM messages WHERE chat_username='a@chatroom'"), [(2,)])

        # Missing state on legacy archive still preserves the single legacy group ID.
        self.args.memory_db.unlink()
        self.seed_legacy_archive(
            [("a@chatroom", "演练一群", "Msg_old", "message/message_0.db", "2025-01-01T00:00:00+00:00")],
            [legacy_msg],
        )
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("UPDATE contact SET nick_name='已改名' WHERE username='a@chatroom'")
        res = self.step()
        self.assertEqual(res["state"], "identity_pending")
        self.assertEqual(self.query(sql), [("a@chatroom", "missing")])

        # Multiple legacy group IDs sharing a title immediately conflict without picking one.
        self.args.memory_db.unlink()
        self.seed_legacy_archive(
            [
                ("a@chatroom", "演练一群", "Msg_old_a", "message/message_0.db", "2025-01-01T00:00:00+00:00"),
                ("d@chatroom", "演练一群", "Msg_old_d", "message/message_0.db", "2025-01-01T00:00:00+00:00"),
            ],
            [legacy_msg],
        )
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("UPDATE contact SET nick_name='演练一群' WHERE username='a@chatroom'")
        res = self.step()
        self.assertEqual(res["state"], "identity_pending")
        self.assertEqual(res["ingest"]["matched_groups"], 0)
        self.assertEqual(self.query(sql), [("", "conflict")])
        self.assertEqual(self.query("SELECT chat_username,message_uid FROM messages"), [("a@chatroom", "legacy-1")])

    def test_chatroom_nicknames_override_global_contact_names_and_fallback_safely(self):
        self.populate()
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute(
                "CREATE TABLE chatroom_member(chat_room_id TEXT, member_username TEXT, display_name TEXT)"
            )
            db.execute(
                "INSERT INTO chatroom_member VALUES('a@chatroom','member1','值班组小甲')"
            )
        res = self.step()
        self.assertTrue(res["ok"], res)
        self.assertEqual(
            self.query("SELECT chat_username,member_username,display_name FROM history_names"),
            [("a@chatroom", "member1", "值班组小甲")],
        )
        # Missing optional nickname tables fall back cleanly to global contact display name.
        with closing(sqlite3.connect(self.contacts)) as db, db:
            db.execute("DROP TABLE chatroom_member")
        self.args.force_refresh = True
        res = self.step()
        self.assertTrue(res["ok"], res)
        self.assertEqual(
            self.query("SELECT chat_username,member_username,display_name FROM history_names"),
            [("a@chatroom", "member1", "小甲")],
        )

    def test_wal_is_included_without_modifying_the_live_database(self):
        self.populate()
        with closing(sqlite3.connect(self.messages)) as db:
            db.execute("PRAGMA journal_mode=WAL")
            db.execute("PRAGMA wal_autocheckpoint=0")
            table = self.names["a@chatroom"]
            db.execute(f"INSERT INTO [{table}] VALUES(3,13,1,1,2,?,0,0,0,1,0,'',?,NULL,NULL,0)",
                       (self.now + 1, "member1:\n来自 WAL"))
            db.commit()
            self.assertTrue(Path(str(self.messages)+"-wal").is_file())
            self.assertEqual(self.step()["ingest"]["messages"], 2)
            self.assertEqual(db.execute(f"SELECT count(*) FROM [{table}]").fetchone(), (3,))


if __name__ == "__main__":
    unittest.main()
