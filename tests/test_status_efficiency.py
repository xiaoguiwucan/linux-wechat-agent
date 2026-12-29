"""Status polling tests with disposable SQLite files and a simulated reply clock."""

from contextlib import closing
from pathlib import Path
import sqlite3
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from agent_console import app


class StatusEfficiencyTests(unittest.TestCase):
    def setUp(self):
        tmp = self.enterContext(tempfile.TemporaryDirectory())
        root = Path(tmp)
        self.enterContext(patch.multiple(
            app,
            MEMORY_DB=root / "memory.sqlite",
            AI_DB=root / "ai.sqlite",
            SEMANTIC_STATE_FILE=root / "semantic.json",
            AUTO_REPLY_STATE_FILE=root / "reply.json",
            AUTO_REPLY_LAST_ACTIVE=False,
        ))

    def test_all_counts_share_two_readonly_connections(self):
        expected = {}
        for path, tables in (
            (app.MEMORY_DB, ("messages", "chats", "ingest_runs")),
            (app.AI_DB, ("ai_chunks", "ai_vectors", "ai_indexed_messages", "ai_index_runs",
                         "ai_memory_extract_runs", "agent_skill_runs", "ai_facts", "ai_people_profiles",
                         "ai_group_summaries", "ai_graph_edges", "reply_outbox")),
        ):
            with closing(sqlite3.connect(path)) as db, db:
                for table in tables:
                    count = len(expected) + 1
                    db.execute(f"CREATE TABLE {table}(id INTEGER)")
                    db.executemany(f"INSERT INTO {table} VALUES (?)", [(n,) for n in range(count)])
                    field = table.removeprefix("ai_")
                    expected[field if field in {"facts", "people_profiles", "group_summaries", "graph_edges"} else table] = count

        with patch.object(app, "db_connect", wraps=app.db_connect) as connect, \
             patch.object(app, "init_semantic_memory") as init:
            self.assertEqual(app.memory_status(), expected)
            self.assertEqual(connect.call_count, 2)
            self.assertEqual({call.args[0] for call in connect.call_args_list}, {app.MEMORY_DB, app.AI_DB})
            self.assertTrue(all(call.kwargs["readonly"] for call in connect.call_args_list))
            init.assert_not_called()

    def test_empty_partial_and_restored_databases(self):
        with patch.object(app, "init_semantic_memory") as init:
            self.assertEqual(list(app.memory_status().values()), [0] * 14)
            self.assertEqual(app.semantic_runs()["runs"], [])
            self.assertFalse(app.AI_DB.exists())
            self.assertFalse(app.MEMORY_DB.exists())
            with closing(sqlite3.connect(app.AI_DB)) as db:
                db.executescript("CREATE TABLE ai_facts(id INTEGER); INSERT INTO ai_facts VALUES (1);")
            self.assertEqual(app.memory_status()["facts"], 1)
            self.assertEqual(app.semantic_runs()["runs"], [])
            app.AI_DB.unlink()
            init.assert_not_called()

        # The startup/write path still creates the schema. Status reads must
        # observe the replacement file and retain the API's parsing and limits.
        with closing(app.db_connect(app.AI_DB)) as db, db:
            with patch.object(app, "db_connect", return_value=db):
                app.init_semantic_memory()
            db.executemany(
                "INSERT INTO ai_memory_extract_runs(started_at, error, details_json) VALUES (?, ?, ?)",
                [("first", None, "{}"), ("second", '[{"error":"timeout"}]', '{"n":2}')],
            )
        with patch.object(app, "init_semantic_memory") as init:
            self.assertEqual(app.memory_status()["facts"], 0)
            self.assertEqual(app.memory_status()["ai_memory_extract_runs"], 2)
            data = app.semantic_runs(1)
            init.assert_not_called()
        self.assertTrue(data["ok"])
        self.assertEqual(len(data["runs"]), 1)
        row = data["runs"][0]
        self.assertEqual(row["started_at"], "second")
        self.assertEqual(row["details"], {"n": 2})
        self.assertEqual(row["errors"], [{"error": "timeout"}])
        self.assertTrue(row["error_summary"])

    def run_loop(self, senders):
        class StopLoop(BaseException):
            pass

        now = 0
        sleeps, writes = [], []
        write_state = app.write_auto_reply_state

        def record(payload):
            writes.append((now, payload))
            write_state(payload)

        def sleep(seconds):
            nonlocal now
            now += seconds
            sleeps.append(seconds)
            if len(sleeps) == len(senders):
                raise StopLoop

        clock = SimpleNamespace(monotonic=lambda: now, sleep=sleep)
        with patch.object(app, "time", clock), \
             patch.object(app, "initialize_auto_reply_state"), \
             patch.object(app, "read_config", side_effect=[{"reply_sender": s} for s in senders]), \
             patch.object(app, "write_auto_reply_state", side_effect=record), \
             patch.object(app, "auto_reply_once", return_value={}) as reply, \
             patch.object(app, "add_auto_reply_event") as event, \
             self.assertRaises(StopLoop):
            app.auto_reply_loop()
        return sleeps, writes, reply, event

    def test_inactive_writes_once_per_minute_but_wakes_every_five_seconds(self):
        sleeps, writes, reply, event = self.run_loop([{"poll_interval_seconds": 300}] * 25)
        self.assertEqual(sleeps, [5] * 25)
        self.assertEqual([ts for ts, _ in writes], [0, 60, 120])
        self.assertEqual(writes[0][1]["live"]["phase"], "disabled")
        self.assertEqual(writes[0][1]["last_skip_reason"], "sender_disabled")
        self.assertNotIn("live", writes[1][1])
        self.assertIn("last_checked_at", writes[1][1])
        reply.assert_not_called()
        event.assert_not_called()

    def test_pause_resume_and_disable_do_not_wait_for_heartbeat(self):
        active = {"enabled": True, "mode": "auto_send", "poll_interval_seconds": 1}
        paused = {**active, "maintenance_paused": True}
        disabled = {**active, "enabled": False}
        sleeps, writes, reply, event = self.run_loop([disabled, paused, paused, active, active, paused, active, disabled])
        self.assertEqual(sleeps, [1] * 8)
        self.assertEqual([ts for ts, _ in writes], [0, 1, 3, 4, 5, 6, 7])
        self.assertEqual([p["live"]["phase"] for _, p in writes if "live" in p],
                         ["disabled", "paused", "paused", "disabled"])
        self.assertEqual(sum(p["running"] for _, p in writes), 3)
        self.assertEqual(reply.call_count, 3)
        self.assertEqual([call.args[0] for call in event.call_args_list], ["enabled", "enabled"])
        self.assertFalse(app.auto_reply_state()["running"])
