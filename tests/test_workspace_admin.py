"""Workbench settings and complete export response regression tests."""
from copy import deepcopy
import io
import json
import unittest
from unittest.mock import Mock, patch

from agent_console import app


class WorkspaceAdminTests(unittest.TestCase):
    def test_backup_download_is_not_a_preview(self):
        blob = "测试" * 15000
        handler = Mock(wfile=io.BytesIO())
        value = {"ok": True, "zip_base64": blob, "backup": [{"content": blob}]}
        app.json_response(handler, value, complete=True)
        self.assertEqual(json.loads(handler.wfile.getvalue()), value)
        handler.wfile = io.BytesIO()
        app.json_response(handler, value)
        self.assertEqual(json.loads(handler.wfile.getvalue())["zip_base64"]["length"], len(blob))

    def test_partial_extract_setting_preserves_group(self):
        config = deepcopy(app.DEFAULT_CONFIG)
        config["semantic_extract"]["chat_username"] = "example@chatroom"
        new = app.sanitize_config({"semantic_extract": {"min_new_messages": 7}}, config)
        self.assertEqual(new["semantic_extract"]["chat_username"], "example@chatroom")
        self.assertEqual(new["semantic_extract"]["min_new_messages"], 7)

    def test_image_profile_key_bound_to_its_saved_endpoint(self):
        config = deepcopy(app.DEFAULT_CONFIG)
        config["llm_profiles"] = []
        old = dict(config["skills"]["image_understanding"], base_url="https://a.invalid/v1",
                   api_key="only-for-a", profile_id="", use_active_profile=False)
        with patch.object(app, "effective_skill_settings", return_value=old):
            for url, expected in (("https://a.invalid/v1/", "only-for-a"), ("https://b.invalid/v1", "")):
                payload = {"config": {"base_url": url, "api_key_configured": True}}
                self.assertEqual(app.image_skill_profile_from_payload(payload, config)["api_key"], expected)
        with patch.object(app, "skill_by_id", return_value={"config": old, "source": "builtin"}):
            self.assertFalse(app.update_skill_config("image-understanding", payload)["ok"])

    def test_simple_rule_member_checks_do_not_call_a_model(self):
        config = deepcopy(app.DEFAULT_CONFIG)
        config["reply_sender"]["excluded_members_by_chat"] = {"示例群": ["成员甲"]}
        with patch.object(app, "workspace_group_id", return_value=""), patch.object(app, "request_llm") as mock:
            for name in ("成员甲", "我", ""):
                data = app.workspace_plan({"chat": "示例群", "check_sender": name}, config)
                self.assertFalse(data["sender_allowed"])
            mock.assert_not_called()
