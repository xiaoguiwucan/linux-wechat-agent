"""Read-only desktop adapter. Invoked only by a bounded, unprivileged exec."""
import hashlib
import json
import os
from pathlib import Path
import sys
import time

import dbus
from dbus.mainloop.glib import DBusGMainLoop
import gi
from gi.repository import GLib

targets = set(sys.argv[1].split(","))


def wanted(title):
    return hashlib.sha256(title.encode("utf-8")).hexdigest() in targets


def emit(kind, **payload):
    try:
        print(json.dumps(dict(kind=kind, at=int(time.time()), **payload), ensure_ascii=False))
    except BrokenPipeError:
        os._exit(0)


def clients():
    for p in Path("/proc").glob("[0-9]*"):
        try:
            if p.stat().st_uid == os.getuid() and (p / "comm").read_text().strip() == "wechat":
                # Only the session bus address. Never pass the process environment
                # or the address to the workspace or diagnostics.
                for item in (p / "environ").read_bytes().split(b"\0"):
                    if item.startswith(b"DBUS_SESSION_BUS_ADDRESS=unix:"):
                        yield int(p.name), item.split(b"=", 1)[1].decode()
                        break
        except OSError:
            continue


(pid, address), = clients()
os.environ["DBUS_SESSION_BUS_ADDRESS"] = address
DBusGMainLoop(set_as_default=True)
session = dbus.SessionBus()
service = "org.freedesktop.Notifications"
dbus_name, dbus_path = "org.freedesktop.DBus", "/org/freedesktop/DBus"


def notified(_, msg):
    if msg.get_interface() != service or msg.get_member() != "Notify" or msg.get_sender() not in names:
        return
    args = msg.get_args_list(byte_arrays=True)
    if len(args) != 8:
        return
    title, body = str(args[3]), str(args[4])
    # Only exact group titles. Do not guess the author from a summary,
    # subheading, a masked notification, or another application's traffic.
    if wanted(title) and 0 < len(body) <= 2300:
        emit("notifications", chat=title, preview=body)


def subscribe():
    bus = dbus.Interface(session.get_object(dbus_name, dbus_path, introspect=False), dbus_name)
    allowed = set()
    for name in session.list_names():
        if name.startswith(":"):
            try:
                if bus.GetConnectionUnixProcessID(name) == pid:
                    allowed.add(str(name))
            except dbus.DBusException:
                pass
    if not allowed or not session.name_has_owner(service):
        return None, set()
    conn = dbus.bus.BusConnection(address)
    obj = conn.get_object(dbus_name, dbus_path, introspect=False)
    match = ("type='method_call',path='/org/freedesktop/Notifications',"
             "interface='org.freedesktop.Notifications',member='Notify',sender='%s'")
    conn.add_message_filter(notified)
    # Never install an empty rule set. It would match unrelated traffic.
    dbus.Interface(obj, dbus_name + ".Monitoring").BecomeMonitor(
        [match % name for name in allowed], dbus.UInt32(0))
    return conn, allowed


try:
    monitor, names = subscribe()
except dbus.DBusException:
    monitor, names = None, set()


def children(node, limit):
    node.clear_cache()
    size = node.get_child_count()
    for index in range(min(limit, size)):
        yield node.get_child_at_index(index)


def find_list(app):
    # Detached rooms are also visible frames of this WeChat process.
    # Only the main frame may provide the sidebar. Qt may omit its
    # accessible name when minimized. Never walk detached chat histories.
    todo = [n for n in children(app, 32) if n and n.get_role_name() == "frame"
            and (n.get_name() or "") in ("微信", "WeChat", "")
            and n.get_state_set().contains(Atspi.StateType.SHOWING)]
    found = []
    for _ in range(900):
        if not todo:
            item, = found
            return item
        node = todo.pop()
        role = node.get_role_name()
        if role in ("tree", "table", "list", "list box"):
            if node.get_name() in ("会话", "会话列表", "聊天列表", "Chats", "Conversations"):
                found.append(node)
        elif role in ("panel", "frame", "filler", "split pane", "layered pane", "root pane", "section"):
            todo.extend(n for n in children(node, 64) if n and n.get_state_set().contains(Atspi.StateType.SHOWING))
    raise ValueError("layout")


previous, listing, app = {}, None, None
pending = False


def scan():
    global pending, listing, previous
    pending = False
    try:
        if not listing or listing.get_state_set().contains(Atspi.StateType.DEFUNCT):
            listing = find_list(app)
        current = {}
        for node in children(listing, 128):
            if not node:
                continue
            node.clear_cache()
            if node.get_role_name() != "list item":
                continue
            title, _, preview = (node.get_name() or "").partition("\n")
            title = title.strip()
            if wanted(title):
                current[title] = preview if title not in current and len(preview) <= 2400 else None
        for title, preview in current.items():
            if preview and previous.get(title) and previous[title] != preview:
                emit("atspi", chat=title, preview=preview, previous=previous[title])
        previous = current
    except (GLib.Error, ValueError, AttributeError):
        previous, listing = {}, None
    return False


def change(*_):
    global pending
    if not pending:
        pending = True
        GLib.idle_add(scan)


def poll():
    # Some Qt builds don't emit property-change for a changed preview.
    change()
    return True


def beat():
    if not Path("/proc", str(pid)).exists():
        os._exit(0)
    emit("health", notifications=bool(monitor and monitor.get_is_connected()),
         available=[hashlib.sha256(t.encode("utf-8")).hexdigest()
                    for t, p in previous.items() if p])
    return True


try:
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi
    Atspi.init()
    Atspi.set_timeout(400, 600)
    app, = (n for n in children(Atspi.get_desktop(0), 128) if n and n.get_process_id() == pid
            and n.get_name().lower() in ("wechat", "微信"))
    scan()
    GLib.timeout_add(400, poll)
    listener = Atspi.EventListener.new(change, None)
    for event in ("object:property-change:accessible-name", "object:children-changed", "object:visible-data-changed"):
        listener.register_with_app(event, [], app)
except (ImportError, GLib.Error, ValueError, AttributeError):
    pass

beat()
GLib.timeout_add_seconds(2, beat)
GLib.MainLoop().run()
