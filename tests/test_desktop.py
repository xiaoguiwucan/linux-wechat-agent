"""End-to-end controller contract on a synthetic desktop, with no live recipients."""

import base64
import os
import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest.mock import Mock, patch

from agent_console import app, desktop_control as dc
from agent_console.pelorus import PelorusError


def b64(s):
    return base64.b64encode(s.encode()).decode()


def node(role, name, *children, text=None, focused=False, x=5):
    return dict(role=role, name=name, children=children, text=text,
                bounds=dict(x=x, y=20, w=30, h=20),
                states=dict(showing=True, enabled=True, editable=text is not None, focused=focused))


class Screen:
    def __init__(self):
        self.target, self.title = "群甲", "群乙"
        self.window = dict(id=7, title="微信", app_id="wechat", mapped=True,
                           focused=True, scale=1, rect=[0, 0, 940, 620])
        self.events = []
        self.draft = ""
        self.query = ""
        self.focused = "input"
        self.timeout = 5
        self.listed = True
        self.commit = True

    def desktop(self):
        return {"windows": [self.window.copy()]}

    def tree(self, wid):
        assert wid == self.window["id"]
        items = [node("heading", self.title),
                 node("entry", "搜索", text=self.query, focused=self.focused == "search", x=10),
                 node("text", "消息输入框", text=self.draft, focused=self.focused == "input", x=400)]
        if self.listed or self.query:
            items.append(node("list", "会话" if self.listed else "搜索结果",
                              node("list item", self.target, x=80)))
        if self.draft == "@alice":
            items.append(node("list", "提醒谁", node("list item", "小明", x=150)))
        rect = dict(x=0, y=0, w=940, h=620)
        return {"tree": dict(node("frame", "微信", *items), bounds=rect), "rect": rect}

    def click(self, x, y):
        self.events.append(("click", x))
        if x == 95:
            self.title, self.focused = self.target, "input"
        elif x == 165:
            self.draft = "@小明"
        else:
            self.focused = "search" if x == 25 else "input"

    def type_text(self, text, replace=False):
        self.events.append(("type", text))
        if self.focused == "search":
            self.query = text if replace else self.query + text
        else:
            self.draft += text

    def key(self, key):
        self.events.append(("key", key))
        if key == "Return" and self.commit:
            self.draft = ""
        if key == "ctrl+v":
            self.draft = "\ufffc"


class ControllerTests(unittest.TestCase):
    def setUp(self):
        self.p = Screen()
        self.legacy = Mock(return_value={"ok": True, "controller": {"clipboard_ready": True}})
        self.enterContext(patch.object(dc.PelorusClient, "from_env", return_value=self.p))
        self.enterContext(patch.dict(os.environ, {"PELORUS_BASE_URL": "http://test",
                                                 "WECHAT_CONTROL_BACKEND": "auto"}))

    def call(self, *args, **kw):
        return dc.dispatch(list(args), self.legacy, **kw)

    def chat(self, *args, **kw):
        return self.call(*args, target=self.p.target, expected_id=7, **kw)

    def test_direct_session_no_search_then_compose_and_submit_once(self):
        opened = self.call("open", "--chat-name-b64", b64("群甲"), "--switch-delay", "0")
        self.assertTrue(opened["ok"], opened)
        self.assertEqual(self.p.events, [("click", 95)])
        self.assertTrue(self.chat("paste", "--text-b64", b64("模拟回复"))["ok"])
        submit = self.chat("submit", expected="模拟回复")
        self.assertTrue(submit["controller"]["input_cleared"])
        self.assertEqual(self.p.events.count(("key", "Return")), 1)
        self.legacy.assert_not_called()

    def test_search_exact_result_does_not_press_enter(self):
        self.p.listed = False
        self.assertTrue(self.call("open", "--chat-name-b64", b64("群甲"), "--switch-delay", "0")["ok"])
        self.assertEqual(self.p.events, [("click", 25), ("type", "群甲"), ("click", 95)])

    def test_preserve_unrelated_draft(self):
        self.p.title, self.p.draft = self.p.target, "人工编辑"
        self.assertFalse(self.chat("paste", "--text-b64", b64("草稿"))["ok"])
        self.assertFalse(self.chat("clear", expected="草稿")["ok"])
        self.assertEqual(self.p.events, [])

    def test_bounded_mention(self):
        self.p.title = self.p.target
        result = self.chat("mention-paste", "--text-b64", b64("模拟回复"),
                           "--mention-display-b64", b64("小明"), "--mention-alias-b64", b64("alice"))
        self.assertTrue(result["ok"], result)
        self.assertEqual(self.p.draft, "@小明 模拟回复")
        self.assertNotIn(("key", "Return"), self.p.events)

    def test_image_clipboard_only_and_late_check(self):
        self.p.title = self.p.target
        result = self.chat("image", "--image-path-b64", b64("image.png"), "--send")
        self.assertTrue(result["ok"], result)
        self.assertEqual(self.legacy.call_args.args[0][0], "clip-image")
        self.assertEqual(self.p.events, [("key", "ctrl+v"), ("key", "Return")])

    def test_late_change_during_delay_blocks_submit(self):
        for obj, k, v in [(self.p, "title", "其他会话"), (self.p, "draft", "已手改"),
                          (self.p.window, "focused", False), (self.p.window, "id", 9)]:
            self.p.title, self.p.draft = self.p.target, "草稿"
            self.p.window.update(focused=True, id=7)
            def switch(_):
                if isinstance(obj, dict):
                    obj[k] = v
                else:
                    setattr(obj, k, v)
            with patch.object(dc.time, "sleep", side_effect=switch):
                self.assertFalse(self.chat("submit", expected="草稿")["ok"])
        self.assertEqual(self.p.events, [])

    def test_no_retry_on_unknown_write(self):
        self.p.title, self.p.draft = self.p.target, "草稿"
        self.p.key = Mock(side_effect=PelorusError("timeout", uncertain=True))
        result = self.chat("submit", expected="草稿")
        self.assertFalse(result["ok"])
        self.assertTrue(result["uncertain"])
        self.p.key.assert_called_once_with("Return")
        self.legacy.assert_not_called()

    def test_only_unsupported_desktop_permits_legacy(self):
        for status in (401, 403, 503, None):
            self.p.desktop = Mock(side_effect=PelorusError("failure", status=status))
            self.assertFalse(self.call("status")["ok"])
        self.p.desktop = Mock(side_effect=PelorusError("unsupported", status=404))
        self.assertFalse(self.call("status", backend="pelorus")["ok"])
        self.legacy.assert_not_called()
        self.assertEqual(self.call("status")["backend"], "x11")

    def test_qr_is_not_a_chat(self):
        self.p.window["rect"] = [0, 0, 280, 380]
        self.assertTrue(self.call("status")["controller"]["login_window"])
        self.assertFalse(self.chat("submit", expected="test")["ok"])
        self.assertFalse(self.call("login-guard-click")["ok"])
        self.assertFalse(self.p.events)

    def test_guard_no_actions_if_waiting_or_auth_unavailable(self):
        with patch.object(app, "read_sync_status", return_value={"state": "waiting_for_account"}), \
             patch.object(app, "public_login_guard_state", return_value={}), \
             patch.object(app, "write_login_guard_state"), patch.object(app, "run_wechat_controller") as action:
            config = {"login_guard": {"enabled": True}}
            self.assertEqual(app.login_guard_once(config)["reason"], "waiting_for_account")
            action.assert_not_called()
            action.return_value = {"ok": False, "error": "401"}
            self.assertEqual(app.login_guard_once(config, force_action=True)["reason"], "controller_unavailable")
            self.assertEqual(action.call_count, 1)
            self.assertEqual(action.call_args.args[0], ["status"])

    def test_first_run_db_does_not_replace_existing_memory(self):
        with tempfile.TemporaryDirectory() as d, patch.object(app, "MEMORY_DB", Path(d)/"memory"/"test.sqlite"):
            app.ensure_first_run_memory()
            with closing(sqlite3.connect(app.MEMORY_DB)) as db:
                self.assertEqual(db.execute("SELECT COUNT(*) FROM chats").fetchone()[0], 0)
                db.execute("CREATE TABLE marker(id)")
            app.ensure_first_run_memory()
            with closing(sqlite3.connect(app.MEMORY_DB)) as db:
                self.assertTrue(db.execute("SELECT COUNT(*) FROM marker").fetchone())

    def test_app_dispatch_and_delivery_with_simulated_recipient(self):
        self.p.title = self.p.target
        verified = {"ok":True, "details":{"controller": app.controller_status()}}
        with patch.object(app, "preferred_chat_display_name", return_value=self.p.target), \
             patch.object(app, "prepare_verified_wechat_chat", return_value=verified), \
             patch.object(app, "verify_reply_draft_owner", return_value={"ok": True}), \
             patch.object(app, "write_sender_state"), patch.object(app, "system_log_event"), \
             patch.object(app, "run_wechat_selkies_command") as legacy:
            result = app.paste_reply_to_wechat("草稿", send=True, chat_username="test", delays={"send_delay_seconds":0})
            self.assertTrue(result["ok"], result)
            self.assertEqual(self.p.events.count(("key","Return")), 1)
            self.p.key = Mock(side_effect=PelorusError("timeout", uncertain=True))
            result = app.paste_reply_to_wechat("测试", send=True, chat_username="test", delays={"send_delay_seconds":0})
            self.assertTrue(result["uncertain"])
            self.assertFalse(result["ok"])
            self.p.key.assert_called_once_with("Return")
            legacy.assert_not_called()

    def test_duplicate_title_or_pending_submission_never_replays(self):
        with tempfile.TemporaryDirectory() as d, patch.object(app, "MEMORY_DB", Path(d)/"title.sqlite"):
            with closing(sqlite3.connect(app.MEMORY_DB)) as db, db:
                db.execute("CREATE TABLE chats (username, display_name)")
                db.execute("CREATE TABLE messages (chat_username, chat_display_name, create_time)")
                db.executemany("INSERT INTO chats VALUES (?,?)", [("u1","A"), ("u2","A")])
                db.executemany("INSERT INTO messages VALUES (?,?,?)", [("u1","Z",1), ("u3","Z",1), ("u3","B",2)])
            self.assertEqual(app.chat_display_name_for("u1"), "A")
            self.assertEqual(app.chat_display_name_for("u3"), "B")
            self.assertFalse(app.prepare_verified_wechat_chat("A", "u1")["ok"])
            self.assertTrue(app.is_completed_auto_outbox({"status":"submitting"}))
            self.assertFalse(self.p.events)

    def test_busy_cycle_does_not_scan_twice(self):
        with app.AUTO_REPLY_CYCLE_LOCK, patch.object(app, "_auto_reply_cycle") as cycle:
            self.assertEqual(app.auto_reply_once()["reason"], "already_running")
            cycle.assert_not_called()
        with patch.object(app, "_auto_reply_cycle", side_effect=ValueError("stop")):
            with self.assertRaises(ValueError):
                app.auto_reply_once()
        self.assertFalse(app.AUTO_REPLY_CYCLE_LOCK.locked())

    def test_explicit_legacy_mode_pins_window_id(self):
        result=self.call("submit", backend="x11", expected_id="123")
        self.assertEqual(result["backend"], "x11")
        self.legacy.assert_called_once_with(["submit","--expected-window","123"],timeout=20)

    def test_docker_exec_reads_late_frames_until_eof(self):
        import struct
        stream = Mock()
        stream.__enter__ = Mock(return_value=stream)
        stream.__exit__ = Mock(return_value=False)
        def frame(text):
            data = text.encode()
            return struct.pack(">BxxxI", 1, len(data)) + data
        stream.recv.side_effect = [
            b"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.docker.raw-stream\r\n\r\n",
            frame("微")[:3], frame("微")[3:] + frame("信"), b""
        ]
        with patch.object(app.socket, "socket", return_value=stream), patch.object(app.socket, "AF_UNIX", 1, create=True):
            self.assertEqual(app.docker_exec_start("example"), "微信")
