"""Offline Qt 4.1.13 accessibility fixtures. No browser, network or real input."""

import base64
import unittest
from unittest.mock import Mock, patch

from agent_console import desktop_control as dc


def node(role, name="", *children, text=None, rect=None, **states):
    return {
        "role": role, "name": name, "children": list(children), "text": text,
        "bounds": dict(zip(("x", "y", "w", "h"), rect)) if rect else None,
        "states": {"enabled": True, "showing": True, "focused": False, **states},
    }


def encoded(text):
    return base64.b64encode(text.encode()).decode()


class QtFixture:
    """The utility window is separate, and its Pelorus tree repeats the main frame."""

    def __init__(self):
        self.win = dict(id=4, app_id="wechat", pid=42, title="微信", type="normal",
                        focused=True, mapped=True, rect=[0, 0, 1280, 900], scale=1)
        self.utility = dict(id=9, app_id="wechat", pid=42, parent=4, type="utility",
                            rect=[72, 72, 322, 298], mapped=True, focused=False)
        self.title = self.editor = self.selected = "演练甲群"
        self.focus = "composer"
        self.search = self.draft = self.popup = None
        self.send_enabled = False
        self.accept_focus = True
        self.inserted = "\ufffc"
        self.events = []
        self.lookup = Mock(return_value=dict(ok=True, x=180, y=185, count=1, matched_by="name"))

    def desktop(self):
        windows = [self.win.copy()]
        if self.popup:
            windows.append(self.utility.copy())
        return {"windows": windows}

    def tree(self, wid):
        assert wid == self.win["id"]
        label = node("label", self.title + "(8)", node("label", self.title), node("label", "(8)"))
        editor = node("text", self.editor, node("filler"), editable=True, rect=[420, 710, 830, 80],
                      focused=self.focus == "composer", text=self.draft)
        # Announced Qt text controls can be focused without having screen bounds.
        search = node("text", "搜索", node("filler"), editable=True,
                      focused=self.focus == "search", text=self.search)
        send = node("button", "发送", node("label", "发送"), enabled=self.send_enabled)
        messages = node("list", "消息", node("list item", "示例",
                                             node("text", self.editor, editable=True)))
        sessions = node("list", "会话", *[
            node("list item", name + "\n示例预览\n10:00", selected=self.selected == name,
                 rect=[60, 80 + i * 64, 330, 64])
            for i, name in enumerate(("演练甲群", "演练乙群"))
        ])
        root = node("frame", "微信",
                    node("split pane", "", node("filler", "", label, send, editor, messages),
                         node("filler", "", search, sessions)), rect=self.win["rect"])
        return {"tree": root, "rect": root["bounds"]}

    def key(self, key):
        if key != "ctrl+f":
            raise AssertionError("Only the search shortcut is permitted by this draft-only fixture")
        self.events.append(("key", key))
        if self.accept_focus:
            self.focus = "search"

    def type_text(self, text, **kwargs):
        self.events.append(("type", text))
        if self.focus == "search":
            self.search, self.popup = text, "search"
        elif self.focus == "composer":
            self.draft = (self.draft or "") + text
            self.send_enabled = True
            if text.startswith("@"):
                self.popup = "mention"
        else:
            raise AssertionError("Text typed outside a recognized editor")

    def click(self, x, y):
        self.events.append(("click", x, y))
        if self.popup == "mention":
            self.draft = self.inserted
        elif self.popup == "search":
            self.title = self.editor = self.selected = self.search
            self.search = None
        elif (x, y) == (225, 176):
            self.title = self.editor = self.selected = "演练乙群"
        elif (x, y) != (835, 750):
            raise AssertionError("Unexpected click")
        self.focus, self.popup = "composer", None


class QtControlTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(dc.time, "sleep", return_value=None))
        self.qt = QtFixture()
        self.driver = dc.Desktop(self.qt, self.qt.desktop(), target="演练甲群",
                                 expected_id=4, popup_lookup=self.qt.lookup)

    def mention(self, name="小禾", alias="sample-user"):
        args = dc.parse_action(["mention-paste", "--text-b64", encoded("草稿"),
                                "--mention-alias-b64", encoded(alias),
                                "--mention-display-b64", encoded(name)])
        self.assertFalse(args.send)
        return self.driver.paste(args)

    def test_selected_group_editor_and_null_document(self):
        tree = self.driver.tree()
        self.assertEqual(tree.selected_title(), "演练甲群")
        self.assertEqual(tree.qt_title(), "演练甲群")
        self.assertTrue(tree.has_title("演练甲群"))
        self.assertEqual(tree.input["name"], "演练甲群")
        self.assertEqual(dc.field_text(tree.input), "")
        self.assertEqual(tree.point(tree.input), (835, 750))
        self.assertIsNone(tree.search["bounds"])
        self.assertFalse(self.qt.events)

    def test_null_document_with_enabled_send_is_not_trusted(self):
        self.qt.send_enabled = True
        with self.assertRaises(ValueError):
            self.mention()
        self.assertFalse(self.qt.events)

    def test_title_selection_or_editor_conflict_blocks_typing(self):
        for prop in ("title", "selected", "editor"):
            with self.subTest(prop=prop), patch.object(self.qt, prop, "演练乙群"):
                self.assertFalse(self.driver.tree().has_title("演练甲群"))
                with self.assertRaises(ValueError):
                    self.mention()
        self.assertFalse(self.qt.events)

    def test_current_chat_avoids_click_and_switch_delay(self):
        result = self.driver.open_chat("演练甲群", 2)
        self.assertEqual(result["method"], "current_chat")
        self.assertTrue(result["title_verified"])
        self.assertEqual(result["switch_delay_seconds"], 0)
        self.assertFalse(self.qt.events)
        dc.time.sleep.assert_not_called()

    def test_open_does_not_disrupt_search_or_popup(self):
        for key in ("search", "popup"):
            with self.subTest(key=key), patch.object(self.qt, key, "search"), self.assertRaises(ValueError):
                self.driver.open_chat("演练乙群", 0)
        self.assertFalse(self.qt.events)

    def test_direct_session_switch_uses_accessible_row(self):
        result = self.driver.open_chat("演练乙群", 0)
        self.assertTrue(result["title_verified"])
        self.assertEqual(self.qt.events, [("click", 225, 176)])
        self.qt.lookup.assert_not_called()

    def test_ctrl_f_and_separate_local_result(self):
        result = self.driver.open_chat("演练乙群", 0, force_search=True)
        self.assertEqual(result["method"], "search")
        self.assertTrue(result["title_verified"])
        self.assertEqual(self.qt.events, [("key", "ctrl+f"), ("type", "演练乙群"), ("click", 180, 185)])
        self.assertEqual(self.qt.lookup.call_args.args[0]["kind"], "search")

    def test_ctrl_f_without_focus_stops_before_typing(self):
        self.qt.accept_focus = False
        with self.assertRaises(ValueError):
            self.driver.open_chat("演练乙群", 0, force_search=True)
        self.assertEqual(self.qt.events, [("key", "ctrl+f")])
        self.qt.lookup.assert_not_called()

    def test_mention_display_query_and_object_replacement_character(self):
        result = self.mention()
        self.assertFalse(result["sent"])
        self.assertTrue(result["input_verify"]["ok"])
        self.assertTrue(result["mention"]["rich"])
        self.assertEqual(self.qt.events, [("type", "@小禾"), ("click", 180, 185), ("type", " 草稿")])
        self.assertEqual(self.qt.draft, "\ufffc 草稿")
        request = self.qt.lookup.call_args.args[0]
        self.assertEqual((request["kind"], request["name"], request["alias"]), ("mention", "小禾", "sample-user"))
        self.assertEqual(request["pid"], self.qt.win["pid"])
        self.assertEqual(request["rect"], self.qt.utility["rect"])
        self.assertTrue(self.driver.verify("草稿", "小禾", rich_mention=True)["ok"])
        self.qt.draft = "@小禾 草稿"
        with self.assertRaises(ValueError):
            self.driver.verify("草稿", "小禾", rich_mention=True)

    def test_plain_text_after_mention_click_stops_before_body(self):
        self.qt.inserted = "@小禾"
        with self.assertRaises(ValueError):
            self.mention()
        self.assertEqual(self.qt.events, [("type", "@小禾"), ("click", 180, 185)])

    def test_existing_draft_and_broadcast_names_are_preserved_without_actions(self):
        with patch.object(self.qt, "draft", "原有内容"), patch.object(self.qt, "send_enabled", True):
            with self.assertRaises(ValueError):
                self.mention()
            self.assertEqual(self.qt.draft, "原有内容")
        for name, alias in (("所有人", "sample-user"), ("小禾", "@all")):
            with self.subTest(name=name, alias=alias), self.assertRaises(ValueError):
                self.mention(name, alias)
        self.assertFalse(self.qt.events)
        self.qt.lookup.assert_not_called()

    def test_unrelated_or_forged_popup_never_clicked(self):
        for key, value in (("parent", 7), ("pid", 43), ("app_id", "other"), ("mapped", False),
                           ("type", "dialog")):
            with self.subTest(key=key), patch.dict(self.qt.utility, {key: value}):
                self.qt.events.clear()
                self.qt.draft, self.qt.send_enabled = None, False
                with self.assertRaises(ValueError):
                    self.mention()
                self.assertEqual(self.qt.events, [("type", "@小禾")])
        self.qt.lookup.assert_not_called()

    def test_moved_popup_or_lost_focus_during_lookup(self):
        for change in ("focus", "popup", "editor", "content"):
            def mutate(_):
                if change == "focus":
                    self.qt.win["focused"] = False
                elif change == "popup":
                    self.qt.utility["rect"] = [80, 72, 322, 298]
                elif change == "content":
                    self.qt.draft = "@小禾苗"
                else:
                    self.qt.focus = "search"
                return {"ok": True, "count": 1, "x": 180, "y": 185}
            with self.subTest(change=change), patch.dict(self.qt.win), patch.dict(self.qt.utility):
                self.qt.focus = "composer"
                self.qt.events.clear()
                self.qt.draft, self.qt.send_enabled = None, False
                self.qt.lookup.side_effect = mutate
                with self.assertRaises(ValueError):
                    self.mention()
                self.assertEqual(self.qt.events, [("type", "@小禾")])

    def test_untrusted_point_or_duplicate_result(self):
        for count, x in ((1, 10), (2, 180)):
            self.qt.events.clear()
            self.qt.draft, self.qt.send_enabled = None, False
            self.qt.lookup.return_value = {"ok": True, "count": count, "x": x, "y": 185}
            with self.assertRaises(ValueError):
                self.mention()
            self.assertEqual(self.qt.events, [("type", "@小禾")])
