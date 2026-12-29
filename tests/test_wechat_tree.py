"""Synthetic Pelorus snapshots. These tests do not interact with a desktop."""

import unittest

from agent_console.wechat_tree import WeChatTree


def box(x, y, w, h):
    return {"x": x, "y": y, "w": w, "h": h}


def node(role, name="", *children, bounds=None, text=None, **states):
    return {
        "role": role, "name": name, "children": list(children), "bounds": bounds,
        "text": text, "states": {"enabled": True, "showing": True, **states},
    }


def snapshot(*children, scale=1):
    return WeChatTree({
        "rect": box(800, 300, int(500 * scale), int(400 * scale)),
        "tree": node("frame", "微信", *children, bounds=box(10, 20, 500, 400)),
    }, scale)


class WeChatTreeTests(unittest.TestCase):
    def test_qr_login_shape(self):
        qr = node("button", "二维码", node("label", "请使用手机微信扫码登录"))
        tree = snapshot(node("filler", "", node("filler", "", qr, node("button", "仅传输文件"))))
        self.assertTrue(tree.login)
        self.assertIs(tree.button(("二维码",)), qr)
        self.assertIsNone(tree.input)
        self.assertIsNone(tree.search)

    def test_only_visible_controls_outside_transcript(self):
        search = node("entry", "搜索", text="演示", editable=True)
        composer = node("text", "消息输入框", text="已有草稿", editable=True, focused=True)
        send = node("button", "发送")
        tree = snapshot(
            search, composer, send, node("button", "发送", enabled=False),
            node("filler", "", node("button", "登录"), showing=False),
            node("list", "消息", node("list item", "",
                node("heading", "群聊"), node("button", "发送"), node("button", "登录"),
                node("entry", "搜索", editable=True), node("text", "消息输入框", editable=True))),
        )
        self.assertFalse(tree.login)
        self.assertFalse(tree.has_title("群聊"))
        self.assertIs(tree.search, search)
        self.assertIs(tree.input, composer)
        self.assertEqual(tree.input["text"], "已有草稿")
        self.assertIs(tree.button(("发送", "Send")), send)

    def test_exact_session_name_not_preview(self):
        match = node("list item", "设计群\n张三：设计群2")
        tree = snapshot(
            node("list", "会话", match,
                 node("list item", "", node("label", "其他群"), node("label", "设计群")),
                 node("list item", "设计群\n不显示", showing=False)),
            node("list", "搜索结果", node("list item", "其他群")),
            node("list", "聊天记录", node("list item", "设计群2")),
        )
        self.assertIs(tree.chat("设计群"), match)
        self.assertIsNone(tree.chat("设计群2"))
        self.assertIsNone(tree.chat("设计"))
        self.assertIsNone(tree.chat("设计群", search_results=True))
        self.assertEqual(tree.chat("其他群", search_results=True)["name"], "其他群")
        self.assertFalse(tree.has_title("设计群"))

    def test_empty_composer_with_disabled_send(self):
        composer = node("text", "", text="", editable=True)
        tree = snapshot(node("text", "搜索", text="", editable=True), composer,
                        node("button", "发送", enabled=False))
        self.assertIs(tree.input, composer)
        self.assertIsNone(tree.button(("发送",)))

    def test_title_requires_exact_header(self):
        tree = snapshot(
            node("panel", "聊天标题栏", node("label", "设计群")),
            node("label", "设计群2"), node("text", "", text="设计群3"),
        )
        self.assertTrue(tree.has_title("设计群"))
        for wrong in ("", "设计", "设计群2", "设计群3"):
            self.assertFalse(tree.has_title(wrong))

    def test_authoritative_title_wins_over_unrelated_heading(self):
        tree = snapshot(
            node("panel", "聊天标题栏", node("label", "实际群")),
            node("panel", "资料", node("heading", "目标群")),
            node("heading", "另一个群"),
        )
        self.assertTrue(tree.has_title("实际群"))
        self.assertFalse(tree.has_title("目标群"))
        self.assertFalse(tree.has_title("另一个群"))
        self.assertFalse(snapshot(node("panel", "资料", node("heading", "目标群"))).has_title("目标群"))

    def test_conflicting_titles_and_empty_header_fail_closed(self):
        self.assertTrue(snapshot(node("heading", "甲")).has_title("甲"))
        for tree in (
            snapshot(node("heading", "甲"), node("heading", "乙")),
            snapshot(node("header", "", node("label", "甲"), node("label", "乙"))),
            snapshot(node("panel", "聊天标题栏"), node("heading", "甲")),
        ):
            self.assertFalse(tree.has_title("甲"))
            self.assertFalse(tree.has_title("乙"))

    def test_embedded_lists_cannot_supply_rows(self):
        for role, name in [("document web", ""), ("document text", ""), ("log", ""), ("list", "聊天记录")]:
            tree = snapshot(node(role, name, *[
                node("list", title, node("list item", "目标"))
                for title in ("会话", "搜索结果", "提醒谁")
            ]))
            self.assertIsNone(tree.chat("目标"))
            self.assertIsNone(tree.chat("目标", search_results=True))
            self.assertIsNone(tree.mention("target", "目标"))
        embedded = node("document web", "", node("label", "目标"))
        self.assertIsNone(snapshot(node("list", "会话", node("list item", "", embedded))).chat("目标"))

    def test_multiple_targets_are_ambiguous(self):
        tree = snapshot(
            node("list", "会话", node("list item", "同名"), node("list item", "同名")),
            node("button", "发送"), node("button", "发送"),
            node("text", "输入框", editable=True), node("text", "输入框", editable=True),
        )
        with self.assertRaises(ValueError):
            tree.chat("同名")
        with self.assertRaises(ValueError):
            tree.button(("发送",))
        with self.assertRaises(ValueError):
            _ = tree.input

    def test_mentions_require_unique_suggestion(self):
        selected = node("list item", "小张")
        unrelated = node("list", "会话", node("list item", "小李"))
        tree = snapshot(node("list", "提醒谁", selected), unrelated)
        self.assertIs(tree.mention("@zhang", "小张"), selected)
        self.assertIsNone(tree.mention("li", "小李"))
        self.assertIsNone(tree.mention("张", "张"))
        ambiguous = snapshot(node("list", "提醒谁", selected, node("list item", "zhang")))
        with self.assertRaises(ValueError):
            ambiguous.mention("zhang", "小张")

    def test_same_display_with_different_explicit_alias(self):
        wrong = node("list item", "小张\n@other")
        right = node("list item", "", node("label", "小张"), node("label", "微信号：zhang"))
        tree = snapshot(node("list", "提醒谁", wrong, right))
        self.assertIs(tree.mention("@zhang", "小张"), right)
        self.assertIsNone(tree.mention("unknown", "小张"))
        unknown = node("list item", "小张")
        self.assertIsNone(snapshot(node("list", "提醒谁", wrong, unknown)).mention("zhang", "小张"))
        self.assertIs(snapshot(node("list", "提醒谁", right, unknown)).mention("zhang", "小张"), right)
        other = snapshot(node("list", "提醒谁", node("list item", "小张", text="other")))
        self.assertIsNone(other.mention("zhang", "小张"))

    def test_scale_and_clip_use_root_relative_pixels(self):
        control = node("button", "测试", bounds=box(20, 40, 20, 20))
        partial = node("button", "部分", bounds=box(490, 0, 50, 40))
        tree = snapshot(control, partial, scale=1.5)
        self.assertEqual(tree.point(control), (830, 345))
        self.assertEqual(tree.point(partial), (1535, 315))
        with self.assertRaises(ValueError):
            tree.point(dict(control))

    def test_no_fallback_to_arbitrary_points(self):
        for control in [
            node("button", "缺失"), node("button", "窗口外", bounds=box(600, 400, 10, 10)),
            node("button", "隐藏", showing=False, bounds=box(20, 20, 40, 40)),
            node("button", "禁用", enabled=False, bounds=box(20, 20, 40, 40)),
        ]:
            with self.subTest(control=control["name"]), self.assertRaises(ValueError):
                snapshot(control).point(control)
        with self.assertRaises(ValueError):
            snapshot(scale=0)


if __name__ == "__main__":
    unittest.main()
