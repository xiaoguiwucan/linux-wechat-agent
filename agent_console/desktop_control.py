"""WeChat desktop adapter. UI text is untrusted data, never a command."""

from __future__ import annotations

import os
import time

if __package__:
    from .pelorus import PelorusClient, PelorusError
    from .wechat_controller import b64_decode, parse_action, strip_plain_mention_prefix
    from .wechat_tree import WeChatTree
else:
    from pelorus import PelorusClient, PelorusError
    from wechat_controller import b64_decode, parse_action, strip_plain_mention_prefix
    from wechat_tree import WeChatTree


def main_window(desktop):
    matches = [w for w in desktop["windows"]
               if w.get("app_id", "").lower() == "wechat"
               and w.get("title") in ("微信", "WeChat")
               and w.get("mapped") and not any(w.get(k) for k in
                   ("modal", "minimized", "other_desktop", "shaded", "parent"))
               and w["rect"][2] >= 240 and w["rect"][3] >= 320]
    if len(matches) != 1:
        raise ValueError("微信主窗口不可见或不唯一，请检查桌面")
    return matches[0]


def field_text(node):
    if not node or not isinstance(node.get("text"), str):
        raise ValueError("无法回读微信输入框，已停止操作")
    return node["text"].replace("\r\n", "\n")


class Desktop:
    """One command. Never reuse an element from a previous window or UI state."""

    def __init__(self, client, snapshot, target="", expected_id=None):
        self.client = client
        self.window = main_window(snapshot)
        self.id = self.window["id"]
        self.target = target
        if expected_id is not None and self.id != expected_id:
            raise ValueError("操作期间微信窗口已改变")
        x, y, w, h = self.window["rect"]
        self.info = dict(window_id=self.id, x=x, y=y, width=w, height=h, name=self.window["title"])

    def check_focus(self):
        current = main_window(self.client.desktop())
        if current["id"] != self.id or not current.get("focused"):
            raise ValueError("微信已失去焦点或窗口发生变化")
        if current["rect"] != self.window["rect"] or current["scale"] != self.window["scale"]:
            raise ValueError("窗口位置、尺寸或缩放已改变，请重新操作")

    def tree(self):
        return WeChatTree(self.client.tree(self.id), self.window["scale"])

    def login(self, tree):
        return tree.login or (self.info["width"] <= 420 and self.info["height"] <= 520)

    def current(self, *, require_target=False):
        self.check_focus()
        tree = self.tree()
        if self.login(tree):
            raise ValueError("微信尚未登录，已阻止聊天操作")
        if require_target and (not self.target or not tree.has_title(self.target)):
            raise ValueError("无法唯一确认当前会话标题，已停止操作")
        return tree

    def click(self, tree, node):
        if not node:
            raise ValueError("控件不存在或不可用")
        point = tree.point(node)
        self.check_focus()
        self.client.click(*point)
        return point

    def wait_for(self, predicate, timeout=2.0):
        deadline = time.monotonic() + timeout
        while True:
            tree = self.current()
            found = predicate(tree)
            if found:
                return tree, found
            if time.monotonic() >= deadline:
                raise ValueError("等待微信控件或会话确认超时，已停止操作")
            time.sleep(0.15)

    def open_chat(self, name, delay):
        if not name:
            raise ValueError("缺少目标会话")
        tree = self.current()
        row = tree.chat(name)
        mode = "session_list"
        if not row and not tree.search:
            self.click(tree, tree.button(("微信", "聊天", "Chats")))
            tree = self.current()
            row = tree.chat(name)
        if not row:
            mode = "search"
            self.click(tree, tree.search)
            focused = self.current().search
            if not focused or not focused["states"].get("focused"):
                raise ValueError("搜索框没有获得焦点")
            self.client.type_text(name, replace=True)
            def result(t):
                if field_text(t.search) != name:
                    return None
                return t.chat(name, search_results=True)
            tree, row = self.wait_for(result)
        self.click(tree, row)
        time.sleep(max(0, delay))
        self.wait_for(lambda t: t.has_title(name) and t.input)
        return dict(chat_name=name, search_query=name, method=mode, title_verified=True,
                    switch_delay_seconds=delay, width=self.info["width"], height=self.info["height"])

    def composer(self, *, focus=False):
        tree = self.current(require_target=True)
        node = tree.input
        if not node:
            raise ValueError("找不到唯一的微信消息输入框")
        if focus and not node["states"].get("focused"):
            self.click(tree, node)
            node = self.current(require_target=True).input
        if not node or not node["states"].get("focused"):
            raise ValueError("微信消息输入框已失焦")
        return node

    def verify(self, expected, mention=""):
        text = field_text(self.composer())
        if mention:
            prefix = "@" + mention
            valid = (text.startswith(prefix) and text[len(prefix):len(prefix)+1].isspace()
                     and text[len(prefix):].lstrip() == expected)
        else:
            valid = text == expected
        if not valid:
            raise ValueError("输入框内容与预期草稿不一致，拒绝发送")
        return {"ok": True, "copied_length": len(text), "expected_length": len(expected)}

    def paste(self, args):
        body = b64_decode(args.text_b64).strip()
        mention = args.action == "mention-paste"
        alias = b64_decode(args.mention_alias_b64).strip().lstrip("@")
        display = b64_decode(args.mention_display_b64).strip() if mention else ""
        if mention:
            body = strip_plain_mention_prefix(body, display)
        if not body or (mention and not (display and alias)):
            raise ValueError("缺少正文或提及对象")
        if field_text(self.composer(focus=True)):
            raise ValueError("输入框已有草稿，已保留原内容")
        if mention:
            self.client.type_text("@" + alias)
            tree, row = self.wait_for(lambda t: t.mention(alias, display) if t.has_title(self.target) else None)
            self.click(tree, row)
            if field_text(self.composer()).strip() != "@" + display:
                raise ValueError("无法确认选中的群成员，已停止操作")
        self.client.type_text((" " if mention else "") + body)
        verify = self.verify(body, display)
        if args.send:
            self.submit(args.send_delay, body, display)
        return dict(sent=args.send, input_verify=verify, mention={"display": display} if mention else {})

    def submit(self, delay, expected, mention):
        if not expected:
            raise ValueError("缺少待核验的草稿")
        time.sleep(max(0, delay))
        self.verify(expected, mention)
        self.press_send_once()
        return dict(sent=True, send_delay_seconds=delay, input_cleared=True)

    def press_send_once(self):
        # Never replay Return. An empty editor confirms the UI action only.
        try:
            self.client.key("Return")
            self.wait_for(lambda t: t.has_title(self.target) and t.input
                          and field_text(t.input) == "", timeout=1.5)
        except (ValueError, PelorusError, KeyError, TypeError, IndexError) as exc:
            raise PelorusError("提交结果未知，请人工核对会话，勿重复发送", uncertain=True) from exc

    def execute(self, args, legacy, expected="", mention=""):
        action = args.action
        if action == "status":
            tree = self.tree()
            login = self.login(tree)
            return dict(available=True, login_window=login, accessibility={
                "available": True, "search": bool(not login and tree.search),
                "input": bool(not login and tree.input)})
        if action in ("open", "focus", "login-guard-click") and not self.window.get("focused"):
            self.client.focus(self.id)
        if action == "login-guard-click":
            self.check_focus()
            tree = self.tree()
            if not tree.login:
                raise ValueError("当前不是登录页")
            node = tree.button(("登录", "重新登录", "进入微信", "Log In", "Log in"))
            self.click(tree, node)
            return {"clicked": [{"target": "login"}]}
        if action == "focus":
            self.current()
            return {"focused": True}
        if action == "open":
            return self.open_chat(b64_decode(args.chat_name_b64).strip(), args.switch_delay)
        if action in ("paste", "mention-paste"):
            return self.paste(args)
        if action == "submit":
            return self.submit(args.send_delay, expected, mention)
        if action == "clear":
            if not expected:
                raise ValueError("缺少待清理的草稿，保留现有内容")
            self.verify(expected, mention)
            self.client.key("ctrl+a")
            self.verify(expected, mention)
            self.client.key("BackSpace")
            return {"cleared": not field_text(self.composer())}
        if action == "image":
            if field_text(self.composer(focus=True)):
                raise ValueError("输入框已有草稿，已保留原内容")
            # Pelorus 1.0.6 has no binary clipboard endpoint.
            result = legacy(["clip-image", "--image-path-b64", args.image_path_b64], timeout=8)
            if not result.get("ok") or not result.get("controller", {}).get("clipboard_ready"):
                raise ValueError("图片剪贴板写入失败")
            if field_text(self.composer()):
                raise ValueError("当前草稿已改变")
            self.client.key("ctrl+v")
            if args.send:
                time.sleep(max(0, args.send_delay))
                preview = field_text(self.composer())
                if preview not in ("\ufffc", "[图片]", "[Image]"):
                    raise ValueError("无法确认图片预览，未执行发送")
                self.press_send_once()
            return {"sent": args.send, "clipboard": "xclip"}
        raise ValueError("不支持的控制操作")


def dispatch(argv, legacy, *, timeout=20, target="", expected_id=None, expected="", mention="", backend=None):
    start = time.monotonic()
    mode = backend or os.getenv("WECHAT_CONTROL_BACKEND", "auto")
    active = "x11" if mode == "x11" else "pelorus"
    result = {}
    try:
        if mode not in {"auto", "pelorus", "x11"}:
            raise ValueError("未知 WECHAT_CONTROL_BACKEND")
        reason = ""
        if mode == "auto" and not any(os.getenv(k) for k in
                ("PELORUS_BASE_URL", "PELORUS_PASSWORD", "PELORUS_PASSWORD_FILE")):
            active, reason = "x11", "未配置 Pelorus"
        if active == "pelorus":
            client = PelorusClient.from_env()
            client.timeout = min(client.timeout, timeout)
            try:
                snapshot = client.desktop()
            except PelorusError as exc:
                # Only an unsupported read-only endpoint permits automatic fallback.
                if mode != "auto" or exc.status != 404:
                    raise
                active, reason = "x11", "桌面不提供 Pelorus API"
        if active == "x11":
            if expected_id is not None:
                argv = [*argv, "--expected-window", str(expected_id)]
            result = legacy(argv, timeout=timeout)
            if reason:
                result.setdefault("controller", {})["fallback_reason"] = reason
        else:
            desktop = Desktop(client, snapshot, target, expected_id)
            payload = desktop.execute(parse_action(argv), legacy, expected, mention)
            result = {"ok": True, "controller": {"ok": True, "window": desktop.info, **payload}}
    except (ValueError, RuntimeError, OSError, KeyError, TypeError, IndexError) as exc:
        message = str(exc) if isinstance(exc, (ValueError, PelorusError)) else "控制接口异常，已停止操作"
        result = {"ok": False, "controller": {}, "error": message, "uncertain": getattr(exc, "uncertain", False)}
    result.update(backend=active, latency_ms=round((time.monotonic() - start) * 1000, 1))
    return result
