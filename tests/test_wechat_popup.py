"""Fake AT-SPI desktop, with no desktop input or access to a live account."""

import base64
from contextlib import redirect_stdout
from io import StringIO
import json
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from agent_console import wechat_popup as popup


def encode(**overrides):
    data = dict(kind="search", pid=123, rect=[73, 72, 322, 298], name="测试群", alias="")
    data.update(overrides)
    return base64.b64encode(json.dumps(data).encode()).decode()


class Node:
    def __init__(self, role, rect, name="", children=()):
        self.role, self.rect, self.name = role, rect, name
        self.children = list(children)
        self.states = {"showing", "enabled"}

    def get_child_count(self):
        return len(self.children)

    def get_child_at_index(self, index):
        return self.children[index]

    def get_name(self):
        return self.name

    def get_process_id(self):
        return 123

    def get_role_name(self):
        return self.role

    def get_state_set(self):
        return SimpleNamespace(contains=self.states.__contains__)

    def get_extents(self, coord_type):
        assert coord_type == "screen"
        x, y, width, height = self.rect
        return SimpleNamespace(x=x, y=y, width=width, height=height)


class PopupTests(unittest.TestCase):
    def setUp(self):
        self.q = popup.decode_request(encode())
        rect = self.q["rect"]
        self.listing = Node("list", rect)
        self.window = Node("filler", rect, children=[Node("filler", rect, children=[self.listing])])
        self.app = Node("application", None, "wechat", [Node("frame", rect), self.window])
        self.desktop = Node("desktop", None, children=[self.app])
        self.api = SimpleNamespace(
            get_desktop=lambda i: self.desktop,
            CoordType=SimpleNamespace(SCREEN="screen"),
            StateType=SimpleNamespace(SHOWING="showing", ENABLED="enabled", STALE="stale", DEFUNCT="defunct"),
        )

    def add(self, name, height=32):
        x, y, width, _ = self.listing.rect
        top = y + sum(n.rect[3] for n in self.listing.children)
        row = Node("list item", [x, top, width, height], name)
        self.listing.children.append(row)
        return row

    def reject(self, code):
        with self.assertRaises(popup.Refused) as error:
            popup.resolve(self.api, self.q)
        self.assertEqual(error.exception.code, code)

    def test_search_uses_group_section_only(self):
        self.add("搜索网络结果")
        self.add("测试群", 34)
        self.add("联系人")
        self.add("测试群", 64)
        self.add("群聊")
        self.add("测试群", 64)
        self.assertEqual(popup.resolve(self.api, self.q),
                         dict(ok=True, matched_by="name", count=1, x=234, y=298))
        self.q["group"] = False
        self.assertEqual(popup.resolve(self.api, self.q)["y"], 202)

    def test_preview_and_subsequent_sections_do_not_count(self):
        self.add("群聊")
        self.add("其他群\n测试群", 64)
        self.add("聊天记录")
        self.add("测试群", 64)
        self.reject("not_found")

    def test_scale_and_popup_kind_are_checked(self):
        self.add("群聊", 48)
        self.add("测试群", 96)
        self.assertEqual(popup.resolve(self.api, self.q)["y"], 168)
        self.q["kind"] = "mention"
        self.reject("layout")

    def test_duplicate_or_disabled_result(self):
        self.add("群聊")
        self.add("测试群", 64).states.discard("enabled")
        self.reject("unavailable")
        self.add("测试群", 64)
        self.reject("ambiguous")

    def test_mention_ignores_highlight_and_matches_exact_alias(self):
        self.q = popup.decode_request(encode(kind="mention", name="测试人", alias="alice"))
        self.add("@所有人")
        self.add("测试人甲").states.add("selected")
        self.add("alice")
        self.assertEqual(popup.resolve(self.api, self.q),
                         dict(ok=True, matched_by="alias", count=1, x=234, y=152))
        self.add("测试人")
        self.reject("ambiguous")

    def test_partial_mention_row_is_ineligible(self):
        self.q.update(kind="mention", name="张三")
        self.listing.rect = [77, 76, 162, 160]
        for i in range(5):
            self.add(f"姓名{i}")
        self.add("张三")
        self.reject("unavailable")

    def test_wrong_pid_frame_popup_or_ambiguous_app(self):
        self.q["pid"] = 321
        self.reject("application")
        self.q["pid"] = 123
        self.window.rect = [0, 0, 322, 298]
        self.reject("popup")
        self.desktop.children.append(self.app)
        self.reject("application")

    def test_untrusted_layout_and_stale_window(self):
        self.listing.role = "document web"
        self.reject("layout")
        self.window.states.add("stale")
        self.reject("popup")

    def test_changing_candidate_between_reads_is_rejected(self):
        self.add("群聊")
        row = self.add("测试群", 64)
        row.get_name = unittest.mock.Mock(side_effect=["测试群", "其他群"])
        self.reject("stale")

    def test_invalid_request_and_mass_mentions(self):
        for entry in (encode(pid=True), encode(rect=[1, 2, 0, 0]), encode(kind="launch"),
                      encode(group="yes"), encode(kind="mention", name="@所有人"),
                      encode(kind="mention", alias="@all"), encode(kind="mention", alias="全体成员"),
                      encode(name="测试群\n其他群"), "invalid", ""):
            with self.assertRaises(popup.Refused):
                popup.decode_request(entry)

    def test_cli_success_and_error_do_not_disclose_identity(self):
        self.add("群聊")
        self.add("测试群", 64)
        for runtime, expected in [(self.api, 0), (None, 1)]:
            output = StringIO()
            with patch.object(popup, "_api", return_value=runtime), redirect_stdout(output):
                self.assertEqual(popup.main([encode()]), expected)
            result = json.loads(output.getvalue())
            self.assertEqual(result["ok"], expected == 0)
            self.assertNotIn("测试群", output.getvalue())
