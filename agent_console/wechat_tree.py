"""Read a single WeChat Pelorus accessibility snapshot without acting on it.

Names originating in chats are data. Only controls in recognized UI regions
can be targets. A missing or ambiguous control never implies a default row.
"""

from __future__ import annotations

import math
import re


_LISTS = {"list", "list box", "table", "tree", "tree table", "menu", "popup menu"}
_ITEMS = {"list item", "table row", "table cell", "tree item", "menu item"}
_BUTTONS = {"button", "push button", "toggle button"}
_LABELS = {"label", "static", "static text", "heading"}
_EDITORS = {"entry", "text", "editable text", "paragraph", "search box"}
_SESSIONS = {"会话", "会话列表", "聊天列表", "Chats", "Conversations"}
_SEARCH_RESULTS = {"搜索结果", "搜索结果列表", "Search results", "Search Results"}
_MENTIONS = {"提醒谁", "选择提醒的人", "选择要提醒的人", "选择群成员", "@群成员", "提及建议", "Mentions"}
_SEARCH = {"搜索", "搜索框", "搜索联系人、群聊", "Search"}
_COMPOSER = {"消息输入框", "消息输入区", "聊天输入框", "输入消息", "请输入消息", "输入框", "Message", "Type a message"}
_TITLE = {"聊天标题", "会话标题", "聊天标题栏", "Chat title", "Chat header"}
_CONTENT = {"消息列表", "聊天记录", "聊天消息", "聊天内容", "消息", "Messages", "Chat history"}
_UNTRUSTED_ROLES = _ITEMS | {"document web", "document text", "log"}
_EXCLUDED_ROLES = _LISTS | _UNTRUSTED_ROLES


def _role(node: dict) -> str:
    return (node.get("role") or "").lower().replace("_", " ").replace("-", " ")


def _name(node: dict) -> str:
    return (node.get("name") or "").strip()


def _label(node: dict) -> str:
    return _name(node) or (node.get("text") or "").strip()


def _enabled(node: dict) -> bool:
    return node.get("states", {}).get("enabled") is not False


def _walk(node: dict, parents: tuple = ()):
    if node.get("states", {}).get("showing") is False:
        return
    yield node, parents
    for child in node.get("children") or ():
        yield from _walk(child, parents + (node,))


def _unique(items) -> dict | None:
    result = None
    for item in items:
        if result is not None:
            raise ValueError("微信界面存在多个匹配控件，无法唯一定位")
        result = item
    return result


def _rect(value: dict) -> tuple[int, int, int, int]:
    if not isinstance(value, dict) or any(type(value.get(k)) is not int for k in ("x", "y", "w", "h")):
        raise ValueError("微信控件缺少有效边界")
    if value["w"] <= 0 or value["h"] <= 0:
        raise ValueError("微信控件边界为空")
    return value["x"], value["y"], value["w"], value["h"]


def _row_lines(node: dict):
    """The row's own label first, followed by labels outside embedded content."""
    yield from _label(node).splitlines()
    if _name(node) and node.get("text"):
        yield from node["text"].splitlines()
    for child, parents in _walk(node):
        if _role(child) in _LABELS and not any(
            _role(p) in _EXCLUDED_ROLES or _name(p) in _CONTENT for p in parents[1:]
        ):
            yield from _label(child).splitlines()


class WeChatTree:
    def __init__(self, payload: dict, scale: float = 1.0):
        self.root = payload.get("tree")
        self.rect = payload.get("rect")
        self.scale = float(scale)
        if not isinstance(self.root, dict) or not math.isfinite(self.scale) or self.scale <= 0:
            raise ValueError("微信控件树或缩放比例无效")
        self._nodes = list(_walk(self.root))
        # Keep the chat transcript, previews, and embedded documents out of
        # every selector that can type, send, or confirm a login.
        self._controls = [
            (n, parents) for n, parents in self._nodes
            if not any(_role(p) in _EXCLUDED_ROLES
                       or _name(p) in _CONTENT for p in parents)
        ]

    def point(self, node: dict) -> tuple[int, int]:
        """Map a visible control from AT-SPI root coordinates to screen pixels."""
        node = node.get("_source_node", node)
        if not any(n is node for n, _ in self._nodes) or not _enabled(node):
            raise ValueError("微信控件已失效或不可用")
        x, y, w, h = _rect(node.get("bounds"))
        rx, ry, rw, rh = _rect(self.root.get("bounds"))
        sx, sy, sw, sh = _rect(self.rect)

        def center(start, size, origin, extent, pixels):
            low = max(0, math.ceil((start - origin) * self.scale))
            high = min(pixels, math.ceil((min(start + size, origin + extent) - origin) * self.scale))
            if high <= low:
                raise ValueError("微信控件位于窗口可见范围外")
            return (low + high) // 2

        return sx + center(x, w, rx, rw, sw), sy + center(y, h, ry, rh, sh)

    @staticmethod
    def _is_search(node: dict, parents: tuple) -> bool:
        return _role(node) == "search box" or _name(node) in _SEARCH or any(
            _name(p) in _SEARCH for p in parents
        )

    @property
    def search(self) -> dict | None:
        return _unique(
            n for n, parents in self._controls
            if _role(n) in _EDITORS and _enabled(n) and self._is_search(n, parents)
        )

    @property
    def input(self) -> dict | None:
        # The Send button may be disabled while the composer is empty.
        send = self.button(("发送", "Send")) or _unique(
            n for n, _ in self._controls if _role(n) in _BUTTONS and _name(n) in {"发送", "Send"}
        )
        selected = self.selected_title()
        node = _unique(
            n for n, parents in self._controls
            if _role(n) in _EDITORS and _enabled(n) and n.get("states", {}).get("editable")
            and not self._is_search(n, parents)
            and (_name(n) in _COMPOSER or any(_name(p) in _COMPOSER for p in parents)
                 or (send and (not _name(n) or _name(n) == selected)))
        )
        # Qt exposes an empty document as null. Require independent evidence
        # from the disabled Send button before treating null as an empty draft.
        if node and node.get("text") is None and send and send["states"].get("enabled") is False:
            return {**node, "text": "", "_source_node": node}
        return node

    def selected_title(self) -> str:
        item = _unique(n for n in self._rows(_SESSIONS) if n.get("states", {}).get("selected"))
        return next(_row_lines(item), "").strip() if item else ""

    def qt_title(self) -> str:
        """4.1.13 exposes a label 'Group(N)' with children 'Group' and '(N)'."""
        titles = []
        for n, parents in self._controls:
            if _role(n) not in _LABELS or any(_role(p) in _LABELS for p in parents):
                continue
            children = [c for c in n.get("children", []) if _role(c) in _LABELS]
            if len(children) != 2 or not re.fullmatch(r"[（(]\d+[）)]", _label(children[1])):
                continue
            name = _label(children[0])
            if name and _label(n).replace(" ", "") == (name + _label(children[1])).replace(" ", ""):
                titles.append(name)
        if len(titles) > 1:
            raise ValueError("微信群标题不唯一")
        return titles[0] if titles else ""

    @property
    def login(self) -> bool:
        return any(
            (_role(n) in _BUTTONS | {"image"} and _name(n) in {
                "二维码", "登录", "重新登录", "进入微信", "扫码登录", "Log In", "Log in", "QR Code"
            }) or (_role(n) in _LABELS and _label(n) in {
                "请使用手机微信扫码登录", "请在手机上确认登录", "请在手机微信上确认登录"
            }) for n, _ in self._controls
        )

    def button(self, names: tuple[str, ...]) -> dict | None:
        return _unique(
            n for n, _ in self._controls
            if _role(n) in _BUTTONS and _enabled(n) and _name(n) in names
        )

    def _rows(self, regions: set[str]):
        for n, parents in self._nodes:
            if _role(n) not in _ITEMS or not _enabled(n):
                continue
            if any(_role(p) in _UNTRUSTED_ROLES or _name(p) in _CONTENT for p in parents):
                continue
            lists = [p for p in parents if _role(p) in _LISTS]
            if not lists:
                continue
            region = lists[-1]
            if _name(region) in regions or (
                not _name(region) and any(_name(p) in regions for p in parents)
            ):
                yield n

    def chat(self, name: str, *, search_results: bool = False) -> dict | None:
        target = name.strip()
        regions = _SEARCH_RESULTS if search_results else _SESSIONS
        # Never match a name found only in a message preview.
        return _unique(n for n in self._rows(regions) if target and next(_row_lines(n), "").strip() == target)

    def has_title(self, name: str) -> bool:
        target = name.strip()
        selected = self.selected_title()
        if selected and selected != target:
            return False
        # Establish the authoritative title before comparing it to the request.
        # A heading in a profile pane must not override the conversation header.
        headers = {id(n) for n, _ in self._controls
                   if _role(n) in {"header", "title bar"} or _name(n) in _TITLE}
        if headers:
            titles = [_label(n) for n, parents in self._controls
                      if _role(n) in _LABELS | _BUTTONS and _label(n)
                      and any(id(p) in headers for p in parents)]
        else:
            titles = [_label(n) for n, parents in self._controls
                      if _role(n) == "heading" and not any(_name(p) for p in parents[1:])]
        if headers or titles:
            return bool(target and titles == [target])
        # The real client names its edit field after the active session.
        # Require agreement between independent elements, never the preview.
        editor = self.input
        group = self.qt_title()
        if not target or not editor or _name(editor) != target or selected != target:
            return False
        if group:
            return group == target
        return any(_role(n) in _LABELS and _label(n) == target for n, _ in self._controls)

    def mention(self, alias: str, display: str) -> dict | None:
        account = alias.strip().lstrip("@")
        names = {account, display.strip().lstrip("@")} - {""}
        matches, confirmed = [], []
        has_details = False
        for row in self._rows(_MENTIONS):
            lines = _row_lines(row)
            primary = next(lines, "").strip().lstrip("@")
            if primary not in names:
                continue
            # Some clients include the account on a second line or a child
            # label. An explicit mismatch rules out even an exact display name.
            details = {re.sub(r"^(?:微信号|alias|WeChat ID)\s*[:：]\s*", "", line.strip(),
                              flags=re.IGNORECASE).lstrip("@") for line in lines
                       if line.strip() and line.strip() != primary}
            if details:
                has_details = True
                if account and details == {account}:
                    confirmed.append(row)
            else:
                matches.append(row)
        return _unique(confirmed if has_details else matches)
