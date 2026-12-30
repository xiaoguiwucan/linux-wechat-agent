"""Offline AT-SPI replay. No WeChat session, clipboard or network is used."""
import base64
import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
from types import SimpleNamespace as Namespace
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "console-rs" / "src" / "desktop" / "original.py"


class Node:
    def __init__(self, role, name="", children=(), rect=(0, 0, 2752, 930)):
        self.role, self.name, self.items = role, name, list(children)
        x, y, w, h = rect
        self.rect = Namespace(x=x, y=y, width=w, height=h)
        self.visible = True

    def get_state_set(self):
        return Namespace(contains=lambda state: self.visible)

    def get_child_at_index(self, idx):
        return self.items[idx]

    def get_child_count(self):
        return len(self.items)

    def get_role_name(self):
        return self.role

    def get_name(self):
        return self.name

    def get_extents(self, coord):
        return self.rect

    def get_n_actions(self):
        return 1

    def get_action_name(self, idx):
        return "Press"


@unittest.skipUnless(hasattr(os, "O_NOFOLLOW"), "Linux native save path")
class CaptureTests(unittest.TestCase):
    def setUp(self):
        raw = os.environ.get("WECHAT_QA_SAMPLE")
        self.png = Path(raw).read_bytes() if raw else base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        )
        self.assertTrue(self.png.startswith(b"\x89PNG"))
        self.session = Node("list item", "值班群\n甲: [图片] \n03:04\n")
        self.row = Node("list item", "图片", rect=(409, 589, 2342, 180))
        self.window = Node("frame", "微信", [
            Node("list", "会话", [self.session]),
            Node("list", "消息", [Node("list item", "前文"), self.row], (409, 50, 2342, 719)),
        ])
        self.menu = Node("popup menu", children=[
            Node("menu item", "编辑"), Node("menu item", "用窗口打开"),
            Node("menu item", "另存为...", rect=(494, 655, 152, 33)),
        ])
        self.field = Node("text", "文件名称：")
        self.field.value = "image.png"
        save, cancel = Node("button", "保存"), Node("button", "取消")
        save.do_action, cancel.do_action = self.save, self.cancel
        self.dialog = Node("dialog", "另存为...", [self.field, save, cancel])
        self.dialog.visible = self.menu.visible = False
        self.app = Node("application", children=[self.window, self.menu, self.dialog])
        self.actions = []
        spi = Namespace(
            StateType=Namespace(SHOWING=1, ENABLED=2, SELECTED=3),
            CoordType=Namespace(SCREEN=0),
            KeySynthType=Namespace(PRESSRELEASE=1),
            Text=Namespace(get_text=lambda node, *_: node.value),
            EditableText=Namespace(set_text_contents=self.set_name),
            generate_mouse_event=self.input,
            generate_keyboard_event=lambda *_: self.actions.append("escape"),
        )
        modules = {"gi": Namespace(require_version=lambda *_: None),
                   "gi.repository": Namespace(Atspi=spi)}
        with patch.dict(sys.modules, modules):
            self.helper = runpy.run_path(str(SOURCE))
        digest = self.helper["digest"]
        self.scope = digest("值班群"), digest("甲"), "03:04", digest("前文")
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.switch = False
        self.follow = False

    def input(self, x, y, action):
        if action == "b3c":
            self.assertEqual((x, y), (494, 649))
            self.menu.visible = True
            self.actions.append("menu")
        elif action == "b1c":
            self.assertEqual((x, y), (570, 671))
            self.menu.visible, self.dialog.visible = False, True
            self.actions.append("save_as")

    def set_name(self, field, value):
        self.assertEqual(Path(value), self.root / "photo.png")
        field.value = value
        if self.switch:
            self.session.name = self.session.name.replace("甲", "乙")
        if self.follow:
            self.append_command()
        return True

    def save(self, idx):
        self.assertTrue(self.dialog.visible)
        self.actions.append("save")
        Path(self.field.value).write_bytes(self.png)
        self.dialog.visible = False
        return True

    def cancel(self, idx):
        self.actions.append("cancel")
        self.dialog.visible = False
        return True

    def replay(self, limit=8_000_000):
        point = self.helper["pinned"](self.window, *self.scope)
        return self.helper["save"](self.app, self.window, self.scope, point, self.root, limit)

    def test_extensionless_export_uses_fixed_temp_name_and_preserves_bytes(self):
        self.field.value = "photo"
        self.assertEqual(self.png, self.replay())
        self.assertEqual(self.actions, ["menu", "save_as", "save"])

    def test_unknown_extension_is_not_an_extensionless_image(self):
        self.field.value = "photo.exe"
        with self.assertRaisesRegex(ValueError, "format"):
            self.replay()
        self.assertEqual(self.actions, ["menu", "save_as", "cancel"])

    def test_inbound_image_keeps_exact_file(self):
        self.assertEqual(self.png, self.replay())
        self.assertEqual(self.actions, ["menu", "save_as", "save"])

    def history(self):
        digest = self.helper["digest"]
        self.session.name = "值班群\n乙: 看图\n08:41"
        transcript = self.window.items[1].items
        transcript.append(Node("list item", "看图"))
        self.scope = digest("值班群"), digest("甲"), "history", json.dumps({
            "name": digest("图片"), "rect": [409, 589, 2342, 180],
            "previous": digest("前文"), "next": digest("看图"),
        })

    def test_history_row_has_independent_evidence_not_last_speaker(self):
        self.history()
        self.assertEqual(self.png, self.replay())
        self.assertEqual(self.actions, ["menu", "save_as", "save"])

    def test_history_moved_ambiguous_or_changed_context_no_click(self):
        self.history()
        transcript = self.window.items[1].items
        self.row.rect.y += 1
        with self.assertRaises(ValueError):
            self.replay()
        self.row.rect.y -= 1
        transcript[-1].name = "不是原来的消息"
        with self.assertRaises(ValueError):
            self.replay()
        transcript[-1].name = "看图"
        transcript.append(self.row)
        with self.assertRaises(ValueError):
            self.replay()
        self.assertFalse(self.actions)

    def append_command(self):
        self.session.name = "值班群\n甲: 看图\n03:05"
        self.window.items[1].items.append(Node("list item", "看图"))

    def test_command_arrived_before_acquiring_desktop(self):
        self.append_command()
        self.assertEqual(self.png, self.replay())

    def test_immediate_followup_during_dialog_keeps_bound_image(self):
        self.follow = True
        self.assertEqual(self.png, self.replay())

    def test_changed_context_or_duplicate_photo_never_clicks(self):
        self.append_command()
        transcript = self.window.items[1].items
        transcript[0].name = "别的前文"
        with self.assertRaises(ValueError):
            self.replay()
        transcript[0].name = "前文"
        transcript.insert(1, Node("list item", "图片"))
        with self.assertRaises(ValueError):
            self.replay()
        self.assertFalse(self.actions)

    def test_wrong_chat_own_photo_wrong_sender_old_time_and_text_never_click(self):
        for name in ["乙群\n甲: [图片] \n03:04", "值班群\n[图片] \n03:04",
                     "值班群\n乙: [图片] \n03:04", "值班群\n甲: [图片] \n03:03",
                     "值班群\n甲: 图片\n03:04"]:
            self.session.name = name
            with self.assertRaises(ValueError):
                self.replay()
        self.assertFalse(self.actions)

    def test_same_chat_speaker_changed_while_save_dialog_open(self):
        self.switch = True
        with self.assertRaisesRegex(ValueError, "changed"):
            self.replay()
        self.assertEqual(self.actions, ["menu", "save_as", "cancel"])
        self.assertFalse(list(self.root.iterdir()))

    def test_own_message_menu_and_ambiguous_save_action_are_rejected(self):
        for item in ("撤回", "另存为..."):
            self.actions.clear()
            self.menu.items.append(Node("menu item", item))
            with self.assertRaises(ValueError):
                self.replay()
            self.menu.items.pop()
            self.assertEqual(self.actions, ["menu", "escape"])

    def test_per_group_byte_limit_is_enforced_before_export(self):
        with self.assertRaisesRegex(ValueError, "limit"):
            self.replay(len(self.png)-1)


if __name__ == "__main__":
    unittest.main()
