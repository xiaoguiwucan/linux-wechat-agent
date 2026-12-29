"""Workspace selections must not alter the global style switches or legacy clone."""

from copy import deepcopy
import unittest
from unittest.mock import patch

from agent_console import app


class WorkspacePersonaTests(unittest.TestCase):
    def setUp(self):
        self.config = deepcopy(app.DEFAULT_CONFIG)
        self.config["style_personas"].update(
            enabled=False,
            selected_by_chat={"other@chatroom": "other-person"},
        )
        self.config["style_clone"].update(enabled=True, chat_username="old@chatroom", person_key="old")
        self.legacy = deepcopy(self.config["style_clone"])
        self.enterContext(patch.object(app, "read_config", return_value=self.config))
        self.writer = self.enterContext(patch.object(app, "write_json"))
        self.enterContext(patch.object(app, "top_style_person_candidates", return_value=[
            {"chat_username": "local@chatroom", "person_key": "member", "display_name": "本群成员"},
        ]))
        self.enterContext(patch.object(app, "style_personas_cards_for_candidates", return_value={}))
        self.enterContext(patch.object(app, "chat_display_name_for", return_value="测试群"))

    def select(self, **data):
        return app.select_style_persona_api({"workspace_only": True, "chat_username": "local@chatroom", **data})

    def test_select_and_clear_preserve_all_unrelated_settings(self):
        result = self.select(person_key="member", expected_person_key="", enabled=True)
        self.assertEqual(result["selected_person_key"], "member")
        self.assertFalse(result["settings"]["enabled"])
        self.assertEqual(result["settings"]["selected_by_chat"]["other@chatroom"], "other-person")
        self.assertEqual(self.config["style_clone"], self.legacy)
        self.config["style_personas"]["enabled"] = True
        result = self.select(person_key="", expected_person_key="member", enabled=False)
        self.assertEqual(result["selected_person_key"], "")
        self.assertTrue(result["settings"]["enabled"])
        self.assertEqual(result["settings"]["selected_by_chat"], {"other@chatroom": "other-person"})
        self.assertEqual(self.config["style_clone"], self.legacy)
        self.assertEqual(self.writer.call_count, 2)

    def test_missing_key_and_stale_selection_cannot_clear_current_group(self):
        self.config["style_personas"]["selected_by_chat"]["local@chatroom"] = "member"
        self.assertFalse(self.select()["ok"])
        self.assertFalse(self.select(person_key=" ")["ok"])
        self.assertFalse(self.select(person_key="", expected_person_key="old")["ok"])
        self.assertFalse(self.select(person_key="other", expected_person_key="")["ok"])
        self.writer.assert_not_called()

    def test_legacy_selection_still_sets_clone_and_switch(self):
        result = app.select_style_persona_api({"chat_username": "local@chatroom", "person_key": "member"})
        self.assertTrue(result["settings"]["enabled"])
        self.assertEqual(self.config["style_clone"]["person_key"], "member")
        self.assertEqual(self.config["style_clone"]["chat_username"], "local@chatroom")
