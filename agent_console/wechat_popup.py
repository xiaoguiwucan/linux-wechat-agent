"""Read one WeChat utility popup in the desktop user's AT-SPI session.

Pelorus 1.0.6 sometimes returns the main frame's tree for a utility window.
This helper identifies its separate accessibility root by PID and geometry.
It has no input methods. Only a verified screen point leaves the container.
"""

from __future__ import annotations

import base64
import json
import os
from pathlib import Path
import sys


_ERRORS = {
    "request": "微信弹窗检查参数无效",
    "display": "无法识别唯一的桌面显示器",
    "application": "微信进程与辅助功能应用不匹配",
    "popup": "未找到唯一且可见的微信候选窗口",
    "layout": "微信候选窗口结构不符合预期",
    "not_found": "找不到精确匹配的候选项",
    "ambiguous": "存在同名候选项，已停止操作",
    "unavailable": "候选项不可用或未完整显示",
    "stale": "候选窗口已变化，已停止操作",
    "accessibility": "无法读取微信弹窗辅助功能信息",
}
_EVERYONE = {"所有人", "全体成员", "all", "everyone", "all members"}
_SECTIONS = {"群聊", "联系人", "搜索网络结果", "聊天记录", "功能", "常用", "最近"}


class Refused(ValueError):
    def __init__(self, code):
        self.code = code
        super().__init__(_ERRORS[code])


def decode_request(encoded):
    if not isinstance(encoded, str) or len(encoded) > 8192:
        raise Refused("request")
    try:
        q = json.loads(base64.b64decode(encoded, validate=True).decode("utf-8"))
    except (ValueError, RecursionError):
        raise Refused("request") from None
    if not isinstance(q, dict) or q.get("kind") not in ("search", "mention"):
        raise Refused("request")
    rect = q.get("rect")
    if (type(q.get("pid")) is not int or q["pid"] <= 0
            or type(q.get("group", True)) is not bool
            or not isinstance(rect, list) or len(rect) != 4
            or not all(type(x) is int for x in rect) or min(rect[2:]) <= 0):
        raise Refused("request")
    for key in ("name", "alias"):
        value = q.get(key, "")
        if not isinstance(value, str) or len(value.splitlines()) > 1 or "\x00" in value:
            raise Refused("request")
        q[key] = value.strip()
        if q["kind"] == "mention":
            q[key] = q[key].removeprefix("@").strip()
            if q[key].casefold() in _EVERYONE:
                raise Refused("request")
    if not q["name"] and not (q["kind"] == "mention" and q["alias"]):
        raise Refused("request")
    return q


def _one(items, code):
    items = list(items)
    if len(items) != 1:
        raise Refused(code)
    return items[0]


def _inside(outer, inner):
    left, top, width, height = outer
    x, y, w, h = inner
    return w > 0 and h > 0 and left <= x and top <= y and x + w <= left + width and y + h <= top + height


def _rect(api, node):
    b = node.get_extents(api.CoordType.SCREEN)
    return [b.x, b.y, b.width, b.height]


def _children(node):
    count = node.get_child_count()
    if not 0 <= count <= 512:
        raise Refused("layout")
    for i in range(count):
        child = node.get_child_at_index(i)
        if child is None:
            raise Refused("stale")
        yield child


def _showing(api, node):
    state = node.get_state_set()
    return (state.contains(api.StateType.SHOWING)
            and not state.contains(api.StateType.DEFUNCT)
            and not state.contains(api.StateType.STALE))


def _snapshot(api, q):
    application = _one(
        (a for a in _children(api.get_desktop(0)) if a.get_process_id() == q["pid"]
         and (a.get_name() or "").casefold() in {"wechat", "微信"}), "application")
    # Never descend into the main window, chat transcripts or embedded pages.
    popup = _one((n for n in _children(application)
                  if n.get_role_name() == "filler" and _showing(api, n)
                  and _rect(api, n) == q["rect"]), "popup")
    parent = popup
    for role in ("filler", "list"):
        parent = _one((n for n in _children(parent) if _showing(api, n)), "layout")
        if parent.get_role_name() != role:
            raise Refused("layout")
    viewport = _rect(api, parent)
    if not _inside(q["rect"], viewport):
        raise Refused("unavailable")
    rows = []
    for row in _children(parent):
        if row.get_role_name() != "list item":
            raise Refused("layout")
        rows.append(((row.get_name() or "").strip(), _rect(api, row),
                     _showing(api, row) and row.get_state_set().contains(api.StateType.ENABLED)))
    if not _showing(api, popup) or _rect(api, popup) != q["rect"]:
        raise Refused("stale")
    return viewport, rows


def _match(q, viewport, rows):
    hits = []
    if q["kind"] == "search":
        # The flat list mixes web suggestions and local matches. WeChat 4.1.13
        # uses 32/64 logical pixel headings and local results, respectively.
        # Derive the unit from the first heading to tolerate display scaling.
        if not rows or rows[0][0] not in _SECTIONS or rows[0][1][3] <= 0:
            raise Refused("not_found")
        unit = rows[0][1][3]
        section = "群聊" if q.get("group", True) else "联系人"
        active = False
        for text, bounds, enabled in rows:
            if bounds[3] == unit:
                active = text == section and _inside(viewport, bounds)
            elif active and bounds[3] == 2 * unit and text == q["name"]:
                hits.append((bounds, enabled, "name"))
    else:
        # The current keyboard highlight is not proof of a member's identity.
        if any(text in _SECTIONS for text, _, _ in rows):
            raise Refused("layout")
        for text, bounds, enabled in rows:
            value = text.removeprefix("@").strip()
            if not value or value.casefold() in _EVERYONE:
                continue
            if value == q["name"] or value == q["alias"]:
                hits.append((bounds, enabled, "name" if value == q["name"] else "alias"))
    if not hits:
        raise Refused("not_found")
    bounds, enabled, matched = _one(hits, "ambiguous")
    if not enabled or not _inside(viewport, bounds):
        raise Refused("unavailable")
    x, y, w, h = bounds
    return {"ok": True, "x": x + w // 2, "y": y + h // 2, "matched_by": matched, "count": 1}


def resolve(api, q):
    snapshot = _snapshot(api, q)
    result = _match(q, *snapshot)
    if _snapshot(api, q) != snapshot:
        raise Refused("stale")
    return result


def _api():
    if not os.getenv("DISPLAY"):
        displays = [p.name[1:] for p in Path("/tmp/.X11-unix").glob("X*") if p.name[1:].isdigit()]
        os.environ["DISPLAY"] = ":" + _one(displays, "display")
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi
    return Atspi


def main(argv):
    try:
        q = decode_request(_one(argv, "request"))
        result = resolve(_api(), q)
    except Refused as exc:
        result = {"ok": False, "error": str(exc), "code": exc.code}
    except Exception:
        # D-Bus errors may contain window labels or other private content.
        result = {"ok": False, "error": _ERRORS["accessibility"], "code": "accessibility"}
    print(json.dumps(result, ensure_ascii=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
