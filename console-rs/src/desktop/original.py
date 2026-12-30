"""Save only a verified, incoming WeChat photo. No clipboard or screen capture."""
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import signal
import sys
import tempfile
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi as A


def check(condition, code="changed"):
    if not condition:
        raise ValueError(code)


def children(node):
    for idx in range(node.get_child_count()):
        child = node.get_child_at_index(idx)
        if child:
            yield child


def showing(node):
    return node.get_state_set().contains(A.StateType.SHOWING)


def controls(node, depth=0):
    if not showing(node):
        return
    yield node
    if depth < 16 and node.get_role_name() not in ("list", "table", "tree", "list box"):
        for child in children(node):
            yield from controls(child, depth + 1)


def named(nodes, roles, names):
    return [n for n in nodes if n.get_role_name() in roles and n.get_name() in names]


def digest(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def rect(node):
    b = node.get_extents(A.CoordType.SCREEN)
    return b.x, b.y, b.width, b.height


def inside(node, x, y):
    a, b, w, h = rect(node)
    return a <= x < a+w and b <= y < b+h


PHOTO_NAMES = ("图片", "Image", "[图片]", "[Image]")
SAVE_NAMES = ("另存为...", "另存为…", "Save As...", "Save As…")


def exact_name(raw, proof):
    # Hash the raw Qt name including both lines. The quoted person is
    # metadata, never the sender of the image. Literal labels and quoted
    # images are deliberately not interchangeable.
    if not raw or digest(raw) != proof.get("name"):
        return False
    if proof.get("quoted") is not True:
        return raw in PHOTO_NAMES
    match = re.fullmatch(
        r"(图片|Image|\[图片\]|\[Image\])\r?\n引用 ([^:：@＠\r\n]{1,128}) 的消息 [:：] (.+)",
        raw,
    )
    if not match:
        return False
    _, target, text = match.groups()
    return (target == target.strip() and not target.startswith("[") and bool(text.strip())
            and not re.search(r"[\x00-\x1f\x7f-\x9f\u2028\u2029]", target + text))


def historical_index(messages, proof):
    # The controller has already verified the author independently. Bind
    # that exact row using client-derived geometry AND adjacent raw labels.
    target = tuple(proof["rect"])
    check(len(target) == 4 and target[2] >= 180 and target[3] >= 72)
    check(0 < messages.get_child_count() <= 512)
    rows = [messages.get_child_at_index(i) for i in range(messages.get_child_count())]
    candidates = [i for i, row in enumerate(rows)
                  if row and row.get_role_name() == "list item" and showing(row)
                  and exact_name(row.get_name(), proof)]
    hits = [i for i in candidates if rect(rows[i]) == target]
    # A resized thumbnail or an incoming text can move an otherwise intact
    # row. Never click its old position or substitute a new position here.
    # Ask the controller for fresh author, window and neighbour evidence.
    moved = not hits and len(candidates) == 1
    if moved:
        hits = candidates
    check(len(hits) == 1)
    index, = hits
    for key, offset in (("previous", -1), ("next", 1)):
        if proof[key] is None:
            continue
        check(0 <= index + offset < len(rows))
        item = rows[index + offset]
        check(item and showing(item) and item.get_role_name() == "list item")
        check(digest(item.get_name().replace("\r\n", "\n")) == proof[key])
    if moved:
        _, _, w, h = rect(rows[index])
        check(w >= 180 and h >= (144 if proof.get("quoted") else 72), "loading")
        raise ValueError("reflow")
    return index


def pinned(window, group, sender, timestamp, anchor):
    nodes = list(controls(window))
    detached = window.get_name() not in ("微信", "WeChat")
    messages, = named(nodes, ["list"], ["消息", "Messages"])
    if detached:
        # Minimized Qt frames may disappear from the second AT-SPI connection.
        # The Rust caller binds sender + sidebar and supplies exact row proof.
        check(digest(window.get_name()) == group and timestamp == "history")
    else:
        sessions, = named(nodes, ["list"], ["会话", "Chats"])
        session, = [n for n in children(sessions)
                    if showing(n) and n.get_name().strip()
                    and digest(n.get_name().strip().splitlines()[0].strip()) == group
                    and n.get_state_set().contains(A.StateType.SELECTED)]
        lines = session.get_name().strip().splitlines()
        check(digest(lines[0].strip()) == group)
        if len(lines) >= 4 and lines[-1].strip() in ("消息免打扰", "Mute Notifications", "Muted") and re.fullmatch(r"\d{1,2}:\d\d", lines[-2].strip()):
            lines.pop()
        preview = "\n".join(lines[1:-1]).strip()
        preview = re.sub(r"^\[[1-9]\d{0,5}条(?:未读消息)?\]\s+", "", preview)
        author = re.fullmatch(r"([^:：\n]+)[:：][ \t　]*(.+)", preview)
    index = messages.get_child_count()-1
    check(index >= 0)
    proof = None
    if timestamp == "history":
        proof = json.loads(anchor)
        index = historical_index(messages, proof)
    elif not author or digest(author[1].strip()) != sender:
        raise ValueError("changed")
    elif author[2] in ("[图片]", "[Image]"):
        check(lines[-1].strip() == timestamp)
    else:
        # The caller must already have seen the image with its own exact
        # sender preview. Allow a short text to arrive during this save.
        check(anchor and author[2] == messages.get_child_at_index(index).get_name())
        check(re.fullmatch(r"\d{1,2}:\d\d", lines[-1].strip()))
        matches = [i for i in range(index, max(-1, index-6), -1)
                   if messages.get_child_at_index(i).get_name() in PHOTO_NAMES]
        check(len(matches)==1 and 0 < matches[0] < index)
        index = matches[0]
        previous = messages.get_child_at_index(index-1)
        check(showing(previous) and digest(previous.get_name().replace("\r\n", "\n")) == anchor)
    row = messages.get_child_at_index(index)
    check(row is not None and showing(row) and row.get_role_name() == "list item")
    check(exact_name(row.get_name(), proof) if proof is not None else row.get_name() in PHOTO_NAMES)
    x, y, w, h = rect(row)
    check(x == rect(messages)[0] and w >= 180 and h >= 72)
    if proof is not None and proof.get("quoted") is True:
        # 153px is the observed short photo + quote. Keep the entire row
        # visible and reserve its lower portion for the inline quotation.
        # Never slide the probe down towards the quotation to rescue a crop.
        check((x, y, w, h) == tuple(proof["rect"]))
        check(h >= 144, "loading")
        check(all(inside(box, x, y) and inside(box, x+w-1, y+h-1)
                  for box in (messages, window)))
        at = (x+85, y+60)
        check(sum(1 for item in children(messages)
                  if showing(item) and item.get_role_name() == "list item"
                  and inside(item, *at)) == 1)
        return at, index
    # Qt exposes only a full-width message row. Probe the incoming side,
    # then require the actual WeChat image-only menu at this location.
    at = (x+85, y+min(60, h-12))
    check(inside(messages, *at) and inside(window, *at))
    return at, index


def popup(app, role):
    for _ in range(28):
        other = [n for n in children(app) if showing(n) and n.get_role_name() == role]
        if other:
            item, = other
            return item
        time.sleep(.035)
    raise ValueError("popup")


def press(node):
    check(showing(node) and node.get_state_set().contains(A.StateType.ENABLED), "control")
    actions = [i for i in range(node.get_n_actions()) if node.get_action_name(i) == "Press"]
    check(len(actions) == 1 and node.do_action(actions[0]), "control")


def photo_option(menu):
    items = list(controls(menu))
    choices = named(items, ["menu item"], SAVE_NAMES)
    check(not named(items, ["menu item"], ["撤回", "Recall"]), "changed")
    check(len(choices) == 1 and named(items, ["menu item"], ["编辑", "Edit"])
          and named(items, ["menu item"], ["用窗口打开", "Open in New Window"]), "menu")
    check(choices[0].get_state_set().contains(A.StateType.ENABLED), "loading")
    return choices[0]


def expire(_number, _frame):
    raise ValueError("file")


def dismiss_owned(app, dialog, field, target):
    # Never dismiss a different Save As window or a user's edited path.
    for _ in range(4):
        visible = [n for n in children(app) if showing(n) and n.get_role_name() == "dialog"]
        if len(visible) != 1 or visible[0] != dialog or not showing(dialog):
            return
        if target and field and A.Text.get_text(field, 0, -1) != str(target):
            return
        buttons = named(controls(dialog), ["button", "push button"], ["取消", "Cancel"])
        if len(buttons) != 1:
            return
        press(buttons[0])
        time.sleep(.09)


def save_notice(app, before, submitted):
    # Qt reports this notification as an active top-level "微信" frame,
    # NOT a dialog. Never match a pre-existing (even hidden) frame by title.
    visible = [n for n in children(app) if showing(n)]
    new = [n for n in visible if n not in before]
    if len(new) != 1 or any(n.get_role_name() != "frame" for n in visible):
        return None
    frame, = new
    pid = app.get_process_id()
    if (pid <= 0 or frame.get_process_id() != pid or frame.get_name() != "微信"
            or rect(frame)[2:] != (420, 130)
            or not frame.get_state_set().contains(A.StateType.ACTIVE)):
        return None
    nodes = list(controls(frame))
    labels = [n for n in nodes if n.get_role_name() in ("label", "static", "static text")]
    buttons = [n for n in nodes if n.get_role_name() in ("button", "push button")]
    close = named(buttons, ("button", "push button"), ("关闭",))
    if (len(labels) != 1 or len(close) != 1
            or any(n.get_name() not in ("", "最小化", "关闭") for n in buttons)
            or any(n.get_role_name() in ("text", "entry", "list", "table", "link") for n in nodes)):
        return None
    message = labels[0].get_name()
    success = message in ("已保存1个文件，0个文件未能保存", "已保存1个文件")
    if not success and message != "已保存0个文件，1个文件未能保存":
        return None
    button, = close
    x, y, width, height = rect(button)
    if (button.get_process_id() != pid or labels[0].get_process_id() != pid
            or not button.get_state_set().contains(A.StateType.ENABLED)
            or not (8 <= width <= 100 and 8 <= height <= 65)
            or not inside(frame, x, y) or not inside(frame, x+width-1, y+height-1)
            or not 0 <= time.monotonic() - submitted <= 3):
        return None
    return frame, button, rect(frame), rect(button), message, success


def close_save_notice(app, before, submitted):
    notice = save_notice(app, before, submitted)
    if notice is None:
        return None
    # The native close button has no Press action. Recheck ownership, focus
    # and geometry after hover. No global key or fallback window close.
    x, y, width, height = notice[3]
    point = (x+width//2, y+height//2)
    A.generate_mouse_event(*point, "abs")
    time.sleep(.04)
    if save_notice(app, before, submitted) != notice:
        return None
    A.generate_mouse_event(*point, "b1c")
    return notice[-1]


def save(app, window, scope, selection, directory, limit):
    point, index = selection
    menu = dialog = field = target = None
    # Leave time before the outer process timeout to clean up our own UI.
    signal.signal(signal.SIGALRM, expire)
    signal.setitimer(signal.ITIMER_REAL, 5.6)
    try:
        before = list(children(app))
        check(all(n.get_role_name() == "frame" and rect(n)[2:] != (420, 130)
                  for n in before if showing(n)), "popup")
        A.generate_mouse_event(*point, "abs")
        # Hovering or decoding a thumbnail can reflow the list. Re-read
        # every target before opening a context menu, including plain images.
        check(pinned(window, *scope) == selection)
        A.generate_mouse_event(*point, "b3c")
        menu = popup(app, "popup menu")
        option = photo_option(menu)
        x, y, w, h = rect(option)
        check(w >= 40 and h >= 12 and option.get_state_set().contains(A.StateType.ENABLED), "menu")
        at = (x+w//2, y+h//2)
        A.generate_mouse_event(*at, "abs")
        time.sleep(.04)
        check(showing(option) and inside(menu, *at) and inside(option, *at), "menu")
        A.generate_mouse_event(*at, "b1c")
        current = popup(app, "dialog")
        check(current.get_name() in SAVE_NAMES, "dialog")
        dialog = current
        nodes = list(controls(dialog))
        field, = named(nodes, ["text"], ["文件名称：", "文件名：", "File name:"])
        button, = named(nodes, ["button","push button"], ["保存", "Save"])
        # Some Linux WeChat builds leave the proposed name extensionless.
        # Only use a constant temporary filename here. The Rust importer checks
        # the actual bytes, format, dimensions and size before persisting it.
        ext = Path(A.Text.get_text(field,0,-1)).suffix.lower() or ".png"
        check(ext in (".png", ".jpg", ".jpeg", ".webp", ".gif"), "format")
        target = directory / ("photo"+ext)
        check(not target.exists() and A.EditableText.set_text_contents(field, str(target)), "control")
        time.sleep(.055)
        check(A.Text.get_text(field,0,-1) == str(target) and showing(dialog), "control")
        check(pinned(window, *scope)[1] == index)
        before_save = list(children(app))
        check(all(n == dialog or n in before for n in before_save if showing(n)), "popup")
        before.extend(before_save)
        submitted = time.monotonic()
        press(button)
        ready = notice = None
        for _ in range(63):
            if notice is None and not showing(dialog):
                notice = close_save_notice(app, before, submitted)
                check(notice is not False, "file")
            if target.is_file() and target.stat().st_size >= 20 and not showing(dialog):
                # A success notice can arrive just after the actual write.
                ready = ready or time.monotonic()
                if notice is True or time.monotonic() - ready >= .20:
                    break
            time.sleep(.04)
        check(target.is_file() and not showing(dialog), "file")
        with os.fdopen(os.open(target, os.O_RDONLY | os.O_NOFOLLOW), "rb") as image:
            info = os.fstat(image.fileno())
            check(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid() and info.st_nlink == 1, "file")
            check(info.st_size <= limit, "limit")
            check(info.st_size >= 20, "loading")
            data = image.read(limit+1)
            check(len(data) == info.st_size and os.fstat(image.fileno()).st_size == info.st_size, "file")
        return data
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        if dialog and showing(dialog):
            dismiss_owned(app, dialog, field, target)
        elif menu and showing(menu):
            menus = [n for n in children(app) if showing(n) and n.get_role_name() == "popup menu"]
            if menus == [menu] and not any(n.get_role_name() == "dialog" and showing(n) for n in children(app)):
                A.generate_keyboard_event(9, None, A.KeySynthType.PRESSRELEASE)


def run():
    pid, group, sender, timestamp, anchor, size = sys.argv[1:]
    proc = Path("/proc") / str(int(pid))
    check(proc.stat().st_uid == os.getuid() and (proc/"comm").read_text().strip() == "wechat")
    bus, = [line for line in (proc/"environ").read_bytes().split(b"\0")
            if line.startswith(b"DBUS_SESSION_BUS_ADDRESS=unix:")]
    os.environ["DBUS_SESSION_BUS_ADDRESS"] = bus.split(b"=",1)[1].decode()
    display, = os.listdir("/tmp/.X11-unix")
    os.environ["DISPLAY"] = ":"+display[1:]
    A.init()
    app, = [n for n in children(A.get_desktop(0)) if n.get_process_id() == int(pid)]
    frames = [n for n in children(app) if showing(n)]
    check(all(n.get_role_name() == "frame" for n in frames))
    window, = [n for n in frames if n.get_state_set().contains(A.StateType.ACTIVE)]
    check(window.get_name() in ("微信", "WeChat") or digest(window.get_name()) == group)
    check(window.get_state_set().contains(A.StateType.ACTIVE))
    scope = (group, sender, timestamp, anchor)
    selection = pinned(window, *scope)
    with tempfile.TemporaryDirectory(prefix="workspace-photo-",dir="/tmp") as tmp:
        data = save(app, window, scope, selection, Path(tmp), int(size))
    check(pinned(window,*scope)[1] == selection[1])
    sys.stdout.buffer.write(b"OK\n"+data)


if __name__ == "__main__":
    try:
        run()
    except Exception as error:
        code = str(error) if type(error) is ValueError else ""
        if code not in ("changed","reflow","loading","menu","popup","dialog","control","format","file","limit"):
            code = "unavailable"
        sys.stdout.write(code)
