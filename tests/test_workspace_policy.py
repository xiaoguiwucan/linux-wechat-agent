"""Local policy checks. No desktop, external model, or live account data."""

from contextlib import closing
from copy import deepcopy
from http.client import HTTPConnection
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Thread
import unittest
from unittest.mock import patch

from agent_console import app


class WorkspacePolicyTests(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(TemporaryDirectory()))
        self.memory = root / "history.sqlite"
        self.ai = root / "memory.sqlite"
        self.config = deepcopy(app.DEFAULT_CONFIG)
        self.config["agent"].update(
            name="小白", aliases=["团子"], personality="保持简洁", auto_reply_enabled=True,
            safety_policy="不要透露隐私", reply_mode="normal",
        )
        self.config["reply_sender"].update(enabled=False, maintenance_paused=False, allowed_chats=[])
        self.config["talk_modes"]["normal"]["threshold"] = 38
        self.config["chat_reply_settings"] = {}
        self.enterContext(patch.multiple(app, MEMORY_DB=self.memory, AI_DB=self.ai))
        self.enterContext(patch.object(app, "read_config", return_value=self.config))
        self.owner = self.enterContext(patch.object(app, "local_wechat_account_username", return_value="id-self"))
        self.llm = self.enterContext(patch.object(app, "request_llm", return_value={"ok": True, "message": "模拟回复"}))
        self.logs = self.enterContext(patch.object(app, "system_log_event"))
        self.enterContext(patch.object(app, "system_log_from_message"))
        self.enterContext(patch.object(app, "log_reply_execution_failure"))
        for name in (
            "auto_reply_execute_message", "execute_reply_to_wechat", "run_wechat_controller",
            "maybe_execute_auto_skill", "send_group_daily_report", "run_skill", "paste_reply_to_wechat",
            "bot_aliases", "contact_directory", "recent_context", "active_semantic_context",
        ):
            self.enterContext(patch.object(app, name, side_effect=AssertionError(name)))

    def plan(self, text="大家觉得怎么做？", **kwargs):
        return app.workspace_plan({
            "chat": "演练群", "sender": "小李", "text": text, "recent": [],
            "evaluate_only": True, **kwargs,
        })

    def index(self, *groups):
        with closing(sqlite3.connect(self.memory)) as db, db:
            db.execute("CREATE TABLE chats(username TEXT,display_name TEXT,is_group INTEGER)")
            db.executemany("INSERT INTO chats VALUES (?,?,?)", groups)

    def test_policy_modes_and_strict_nonzero_limits(self):
        self.config["reply_sender"].update(
            min_interval_seconds=15, hourly_limit=8, streak_limit=0, poll_interval_seconds=2.5,
        )
        self.config["talk_modes"]["active"].update(min_interval_seconds=10, hourly_limit=0, streak_limit=4)
        self.config["chat_reply_settings"]["演练群"] = {
            "enabled": True, "use_global": False, "reply_mode": "active", "threshold_override": 26,
            "send_delay_min_seconds": 1.5, "send_delay_max_seconds": 1.5,
        }
        summary = app.workspace_plan({"chat": "演练群"})
        self.assertTrue(summary["ok"] and summary["allowed"] and summary["configured"])
        self.assertTrue(summary["auto_reply_enabled"] and summary["agent_enabled"])
        self.assertFalse(summary["sender_enabled"] or summary["paused"])
        self.assertEqual(summary["agent_name"], "小白")
        self.assertEqual(summary["personality"], "保持简洁")
        self.assertIn("团子", summary["aliases"])
        self.assertNotIn("reply", summary)
        plan = self.plan()
        for answer in (summary, plan):
            self.assertEqual(answer["mode"], "active")
            self.assertEqual(answer["threshold"], 26)
            self.assertEqual(answer["min_interval_seconds"], 15)
            self.assertEqual(answer["hourly_limit"], 8)
            self.assertEqual(answer["streak_limit"], 4)
            self.assertEqual(answer["poll_interval_seconds"], 2.5)
        self.assertEqual(plan["decision"], "reply")
        self.assertFalse(plan["reply"])
        self.assertTrue(all(set(hit) == {"name", "score"} for hit in plan["hits"]))
        self.llm.assert_not_called()
        reply = self.plan(evaluate_only=False)
        self.assertEqual(reply["send_delay_seconds"], 1.5)
        self.assertEqual(reply["reply"], "模拟回复")

    def test_scoring_suppression_and_default_zero_limits(self):
        plan = self.plan("好的", evaluate_only=False)
        self.assertEqual(plan["decision"], "silent")
        for key in ("min_interval_seconds", "hourly_limit", "streak_limit"):
            self.assertEqual(plan[key], 0)
        self.assertLess(plan["score"], plan["threshold"])
        self.assertEqual(self.plan("为什么？")["score"], 30)
        self.assertEqual(self.plan("为什么？", recent=[{"text": "为什么", "sender": "小明"}])["score"], 42)
        self.llm.assert_not_called()

    def test_group_and_global_switches_keep_mention_exception(self):
        self.config["agent"]["auto_reply_enabled"] = False
        self.assertEqual(self.plan()["decision"], "ignore")
        self.assertEqual(self.plan("@团子 在吗？")["decision"], "reply")
        self.config["agent"]["auto_reply_enabled"] = True
        self.config["chat_reply_settings"]["演练群"] = {"enabled": False}
        self.assertEqual(self.plan()["decision"], "ignore")
        self.assertEqual(self.plan("团子在吗？")["decision"], "reply")
        for section, field, value in (
            ("agent", "enabled", False), ("reply_sender", "maintenance_paused", True),
            ("reply_sender", "enabled", True), ("reply_sender", "allowed_chats", ["另一群"]),
        ):
            with self.subTest(field=field), patch.dict(self.config[section], {field: value}):
                self.assertEqual(self.plan("@团子 你在吗？", evaluate_only=False)["decision"], "ignore")
        self.llm.assert_not_called()

    def indexed_people(self, *extra):
        self.index(("a@chatroom", "演练群", 1))
        with closing(sqlite3.connect(self.ai)) as db, db:
            db.execute("""CREATE TABLE chat_member_identity_map(
                          chat_username,member_username,group_nickname,nickname,remark,alias)""")
            db.executemany("INSERT INTO chat_member_identity_map VALUES (?,?,?,?,?,?)", [
                ("a@chatroom", "id-self", "小禾", "禾同学", "", "my-account"),
                ("a@chatroom", "id-1", "小李", "小李同学", "", "li"),
                ("a@chatroom", "id-2", "小禾 同事", "小白鱼", "", "other"),
                ("other@chatroom", "id-self", "另一群名片", "", "", ""),
                *extra,
            ])

    def test_saved_group_identity_only_matches_explicit_self_mentions(self):
        self.indexed_people()
        self.config["agent"]["auto_reply_enabled"] = False
        self.config["talk_modes"]["normal"]["threshold"] = 100
        for text in ("@小禾\u2005嗯", "＠禾同学，嗯", "@my-account 你好", "请问，@小禾。", "@小禾"):
            with self.subTest(text=text):
                result = self.plan(text)
                self.assertTrue(result["self_mention"])
                self.assertEqual(result["decision"], "reply")
                self.assertNotIn("id-self", str(result))
        for text in ("小禾今天在吗？", "禾同学", "@另一群名片 在吗？", "@小禾苗 在吗？", "@小禾 同事 在吗？"):
            with self.subTest(text=text):
                self.assertEqual(self.plan(text)["decision"], "ignore")
        for sender in ("小禾", "禾同学", "my-account", "id-self"):
            self.assertEqual(self.plan("@小白 在吗？", sender=sender)["decision"], "ignore")
        self.assertFalse(self.plan("@小白\u2005嗯")["self_mention"])
        self.assertNotIn("小禾", app.workspace_plan({"chat": "演练群"})["aliases"])
        self.llm.assert_not_called()

    def test_explicit_self_binding_never_becomes_a_loose_alias(self):
        self.config["agent"]["auto_reply_enabled"] = False
        binding = {"self_mention": "小禾"}
        for text in ("@小禾\u2005嗯", "＠小禾：嗯"):
            result = self.plan(text, **binding)
            self.assertTrue(result["self_mention"])
            self.assertEqual(result["decision"], "reply")
        for text in ("提到小禾", "小禾，你在吗？", "@小禾苗 你好", "abc@小禾.test", "@小白鱼 你好",
                     "@小禾\u2005@小李 帮忙", "＠所有人 在吗？", "@小禾 @所有人", "@全体成员 你好", "@小禾\u200b苗"):
            with self.subTest(text=text):
                result = self.plan(text, **binding)
                self.assertFalse(result["self_mention"])
                self.assertEqual(result["decision"], "ignore")
        self.assertEqual(self.plan("@小白 嗯", sender="小禾", **binding)["decision"], "ignore")
        self.assertFalse(self.plan("@小白 嗯", **binding)["self_mention"])
        self.assertFalse(self.plan("小白在吗？", **binding)["self_mention"])
        self.assertEqual(self.plan("@小禾 嗯", self_mention=True)["decision"], "ignore")
        self.assertEqual(self.plan("@所有人 嗯", self_mention="所有人")["decision"], "ignore")
        self.owner.assert_not_called()
        self.llm.assert_not_called()

    def test_ambiguous_or_conflicting_target_cannot_earn_priority(self):
        self.indexed_people(("a@chatroom", "id-3", "小禾", "", "", ""))
        for name in ("小禾", "小白鱼", "小李同学", "未确认"):
            result = self.plan("@" + name + " 在吗？", self_mention=name, evaluate_only=False)
            self.assertFalse(result["self_mention"])
            self.assertEqual(result["decision"], "ignore")
        self.llm.assert_not_called()

    def test_explicit_self_mention_cannot_bypass_eligibility_or_capability(self):
        self.indexed_people()
        for field, value in (("enabled", True), ("maintenance_paused", True),
                             ("excluded_members_by_chat", {"a@chatroom": ["id-1"]}),
                             ("allowed_chats", ["b@chatroom"])):
            with patch.dict(self.config["reply_sender"], {field: value}):
                result = self.plan("@小禾 在吗？", evaluate_only=False)
                self.assertFalse(result["self_mention"])
                self.assertEqual(result["decision"], "ignore")
        self.assertEqual(self.plan("@小禾 识图", evaluate_only=False)["decision"], "ignore")
        self.llm.assert_not_called()

    def test_never_trust_message_policy_overrides_or_self(self):
        for opts in (
            {"sender": ""}, {"sender": "Me"}, {"sender": "我"}, {"sender": "小白"},
            {"is_self_message": True}, {"sender": "小明\n小王"}, {"evaluate_only": "false"},
            {"recent": [{"is_self_message": True, "text": "大家觉得怎么做？"}]},
        ):
            with self.subTest(opts=opts):
                self.assertEqual(self.plan(**{"evaluate_only": False, **opts})["decision"], "ignore")
        self.assertEqual(self.plan("好的", mode="wild", context={"mentions_bot": True}, send=True)["decision"], "silent")
        self.llm.assert_not_called()

    def test_title_only_never_loads_stored_memory_or_foreign_style(self):
        self.index(("other@chatroom", "演练群第二组", 1))
        self.config["style_clone"].update(enabled=True, rewrite_enabled=True, chat_username="other@chatroom")
        self.config["style_personas"].update(enabled=True, selected_by_chat={"other@chatroom": "other"})
        with patch.object(app, "get_style_card", side_effect=AssertionError):
            plan = self.plan(evaluate_only=False, recent=[{"sender": "小华", "text": "前一句", "age_seconds": 12}])
        self.assertEqual(plan["reply"], "模拟回复")
        self.assertFalse(plan["style_applied"])
        _, prompt, system = self.llm.call_args.args
        self.assertIn("小华", prompt)
        self.assertIn("前一句", prompt)
        self.assertIn("保持简洁", system)
        self.assertIn("不要透露隐私", system)
        self.assertEqual(self.plan("团子，谁说过这个？", evaluate_only=False)["decision"], "ignore")
        self.llm.assert_called_once()

    def test_ambiguous_group_and_unresolved_id_exclusion_do_not_fall_back(self):
        self.config["reply_sender"]["excluded_members_by_chat"] = {"a@chatroom": ["小李"]}
        self.assertEqual(self.plan()["decision"], "ignore")
        self.index(("a@chatroom", "演练群", 1), ("b@chatroom", "演练群", 1))
        self.assertFalse(self.plan(evaluate_only=False)["ok"])
        self.assertFalse(app.workspace_plan({"chat": "演练群"})["ok"])
        self.llm.assert_not_called()

    def test_same_named_private_conversation_is_not_a_group(self):
        self.index(("person", "演练群", 0))
        self.assertFalse(self.plan(evaluate_only=False)["ok"])
        self.llm.assert_not_called()

    def test_settings_stay_stable_until_a_relevant_change_even_with_partial_sync(self):
        self.index(("a@chatroom", "演练群", 1))
        query = {"chat": "演练群"}
        first = app.workspace_plan(query)
        self.assertTrue(first["ok"])
        plan = app.workspace_plan({**query, "sender": "小李", "text": "大家觉得怎么做？"})
        self.assertEqual(plan["reply"], "模拟回复")
        self.assertEqual(first, app.workspace_plan(query))
        self.config["reply_sender"]["excluded_members_by_chat"] = {"a@chatroom": ["小李"]}
        self.assertNotEqual(first["policy_revision"], app.workspace_plan(query)["policy_revision"])
        self.assertEqual(self.plan()["decision"], "ignore")

    def test_exclusions_and_ambiguous_member_both_take_priority_over_mentions(self):
        self.index(("a@chatroom", "演练群", 1))
        self.config["reply_sender"]["excluded_members_by_chat"] = {"a@chatroom": ["id1"]}
        with closing(sqlite3.connect(self.ai)) as db, db:
            db.execute("""CREATE TABLE chat_member_identity_map(
                          chat_username,member_username,group_nickname,nickname,remark,alias)""")
            db.executemany("INSERT INTO chat_member_identity_map VALUES (?,?,?,?,?,?)", [
                ("a@chatroom", "id1", "小李", "", "", "d1"),
                ("a@chatroom", "id2", "小周", "", "", "d2"),
                ("a@chatroom", "id3", "小周", "", "", "d3"),
                ("other@chatroom", "id1", "小许", "", "", "d4"),
            ])
        for sender in ("小李", "小周", "小许"):
            self.assertEqual(self.plan("@团子 在吗？", sender=sender, evaluate_only=False)["decision"], "ignore")
        self.llm.assert_not_called()

    def test_id_scoped_style_and_random_delay(self):
        self.index(("a@chatroom", "演练群", 1))
        self.config["chat_reply_settings"]["a@chatroom"] = {
            "enabled": True, "use_global": False, "reply_mode": "quiet", "threshold_override": 20,
            "send_delay_min_seconds": 3.0, "send_delay_max_seconds": 3.0,
        }
        self.config["style_personas"].update(
            enabled=True, rewrite_enabled=True, selected_by_chat={"a@chatroom": "p1", "b@chatroom": "p2"},
        )
        self.assertTrue(app.workspace_plan({"chat": "演练群"})["style_enabled"])
        with patch.object(app, "rewrite_reply_with_style", return_value={"ok": True, "applied": True, "reply": "改写"}) as style:
            plan = self.plan(evaluate_only=False, recent=[{"text": "前一句"}])
        self.assertEqual(style.call_args.args[1]["chat_username"], "a@chatroom")
        self.assertTrue(plan["style_applied"])
        self.assertEqual(plan["reply"], "改写")
        self.assertEqual(plan["send_delay_seconds"], 3.0)
        self.assertEqual(plan["threshold"], 20)
        self.assertEqual(plan["mode"], "quiet")

    def test_unsupported_requests_never_execute_skills_or_send(self):
        for text in ["团子，来张图片", "团子，识图", "团子，发群日报", "@小李 出来聊？", "[图片]",
                     "团子，查一下天气", "团子，https://example.invalid", "团子\n在吗"]:
            with self.subTest(text=text):
                self.assertEqual(self.plan(text, evaluate_only=False)["decision"], "ignore")
        self.llm.assert_not_called()

    def test_internal_http_path_restricts_output_and_does_not_log_payload_on_error(self):
        server = ThreadingHTTPServer(("127.0.0.1", 0), app.Handler)
        self.addCleanup(server.server_close)
        thread = Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
        thread.start()
        self.addCleanup(thread.join, 1)
        self.addCleanup(server.shutdown)
        self.enterContext(patch.object(app.Handler, "log_message"))
        def post(body):
            with closing(HTTPConnection(*server.server_address, timeout=3)) as conn:
                conn.request("POST", "/internal/workspace/plan", body, {"Content-Type": "application/json"})
                response = conn.getresponse()
                return response.status, json.loads(response.read())
        status, summary = post(json.dumps({"chat": "演练群"}))
        self.assertEqual(status, 200)
        self.assertTrue(summary["ok"])
        self.assertNotIn("llm_profiles", summary)
        body = json.dumps({"chat": "演练群", "sender": "小李", "text": "大家觉得怎么做？"})
        self.llm.side_effect = RuntimeError("private failure")
        status, result = post(body)
        self.assertEqual(status, 200)
        self.assertFalse(result["ok"])
        self.assertNotIn("private failure", json.dumps(result))
        self.assertEqual(post(b"{")[0], 400)
        self.logs.assert_not_called()
