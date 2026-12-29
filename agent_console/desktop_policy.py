"""Manage the upstream WeChat launcher and scheduler without logging out a session.

Run status/apply as the Linux desktop user, and launch as the image entrypoint.
Only five validated fields can enter the startup environment from the profile.
"""
from __future__ import annotations

import base64
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import tempfile
import time

PROFILE = Path("/config/.config/wechat-agent/desktop.json")
SCHEDULE = "/scripts/wechat/wechat-nightly-schedule.sh"
START = "/scripts/wechat/wechat-start.sh"
ENTRYPOINT = "/wechat-container-start"
PROC = Path("/proc")
ENV_KEYS = {
    "auto_login": "ENABLE_WECHAT_AUTO_LOGIN",
    "nightly_restart": "ENABLE_WECHAT_NIGHTLY_RESTART",
    "stop_time": "WECHAT_NIGHTLY_STOP_TIME",
    "start_time": "WECHAT_NIGHTLY_START_TIME",
    "delay_seconds": "AUTO_LOGIN_DELAY",
}
SESSION_KEYS = {
    "DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR",
    "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE", "XDG_DATA_DIRS", "USER", "LOGNAME",
    "LANG", "LANGUAGE", "LC_ALL", "QT_IM_MODULE", "GTK_IM_MODULE", "XMODIFIERS",
    "QT_LINUX_ACCESSIBILITY_ALWAYS_ON", "AT_SPI_BUS_ADDRESS", "PULSE_SERVER",
    "QT_QPA_PLATFORM", "GDK_BACKEND", "WAYLAND_DISPLAY",
}


class PolicyError(RuntimeError):
    """Safe, user-facing diagnostic with no process arguments or secrets."""


def _minutes(value: str) -> int:
    if not isinstance(value, str) or not re.fullmatch(r"(?:[01][0-9]|2[0-3]):[0-5][0-9]", value):
        raise ValueError("请使用 24 小时制 HH:MM 时间")
    return int(value[:2]) * 60 + int(value[-2:])


def validate(settings: dict) -> dict:
    if not isinstance(settings, dict) or settings.keys() != ENV_KEYS.keys():
        raise ValueError("请提供全部五项微信启动与重启设置")
    if any(type(settings[k]) is not bool for k in ("auto_login", "nightly_restart")):
        raise ValueError("自动登录和夜间重启必须为布尔值")
    delay = settings["delay_seconds"]
    if type(delay) is not int or not 1 <= delay <= 60:
        raise ValueError("登录延迟应为 1 到 60 秒的整数")
    gap = (_minutes(settings["start_time"]) - _minutes(settings["stop_time"])) % 1440
    if not 2 <= gap <= 720:
        raise ValueError("停止与重新启动之间须间隔 2 分钟至 12 小时，可跨午夜")
    return dict(settings)


def _from_env(env) -> dict:
    return validate({
        "auto_login": env.get("ENABLE_WECHAT_AUTO_LOGIN", "false") == "true",
        "nightly_restart": env.get("ENABLE_WECHAT_NIGHTLY_RESTART", "false") == "true",
        "stop_time": env.get("WECHAT_NIGHTLY_STOP_TIME", "23:30"),
        "start_time": env.get("WECHAT_NIGHTLY_START_TIME", "01:30"),
        "delay_seconds": int(env.get("AUTO_LOGIN_DELAY", "3")),
    })


def _overrides(settings: dict) -> dict:
    return {key: str(settings[field]).lower() for field, key in ENV_KEYS.items()}


def _read() -> dict:
    # launch may run as root. Never follow a final symlink or block on a FIFO.
    try:
        fd = os.open(PROFILE, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))
    except FileNotFoundError:
        return _from_env(os.environ)
    with os.fdopen(fd, "rb") as f:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError("无效的桌面配置文件")
        return validate(json.loads(f.read(4097)))


def _uid() -> int:
    uid = os.geteuid()
    if not uid or uid != int(os.environ.get("PUID") or uid):
        raise PolicyError("请以微信桌面用户执行设置操作")
    return uid


def _argv(pid: int, uid: int) -> list[str]:
    directory = PROC / str(pid)
    try:
        if directory.stat().st_uid == uid:
            raw = (directory / "cmdline").read_bytes().removesuffix(b"\0")
            return os.fsdecode(raw).split("\0")
    except (FileNotFoundError, PermissionError, ProcessLookupError):
        pass
    return []


def _matches(argv: list[str], script: str) -> bool:
    return argv == [script] or (
        len(argv) == 2 and argv[0] in ("/bin/bash", "/usr/bin/bash", "bash") and argv[1] == script
    )


def _find(script: str, uid: int) -> list[int]:
    return [int(p.name) for p in PROC.iterdir()
            if p.name.isdecimal() and _matches(_argv(int(p.name), uid), script)]


def _environment(pid: int, script: str, uid: int, keys: set[str]) -> dict:
    if not _matches(_argv(pid, uid), script):
        raise PolicyError("微信桌面进程已变化，请稍后重试")
    allowed = {key.encode("ascii") for key in keys}
    result = {}
    for entry in (PROC / str(pid) / "environ").read_bytes().split(b"\0"):
        key, _, value = entry.partition(b"=")
        if key in allowed:
            result[key.decode("ascii")] = os.fsdecode(value)
    return result


def _session(uid: int, schedules: list[int]) -> dict:
    for script, pids in ((START, _find(START, uid)), (SCHEDULE, schedules)):
        for pid in pids:
            env = _environment(pid, script, uid, SESSION_KEYS)
            if env.get("DISPLAY") and env.get("DBUS_SESSION_BUS_ADDRESS"):
                return {**env, "HOME": "/config", "PATH": "/usr/local/bin:/usr/bin:/bin",
                        "TZ": os.environ.get("TZ") or "Asia/Shanghai"}
    raise PolicyError("无法确认当前微信桌面会话，已保留原计划")


def _in_window(settings: dict, now: int) -> bool:
    stop, start = _minutes(settings["stop_time"]), _minutes(settings["start_time"])
    # Preserve the pending wake-up and avoid racing the next stop.
    return (now - stop + 1) % 1440 <= (start - stop) % 1440 + 1


def _sleep_pid(pid: int, uid: int) -> int | None:
    children = (PROC / str(pid) / "task" / str(pid) / "children").read_text().split()
    for child in children:
        args = _argv(int(child), uid)
        if len(args) == 2 and args[0] in ("sleep", "/bin/sleep", "/usr/bin/sleep") and args[1].isdecimal():
            return int(child)
    return None


def _stop(pid: int, uid: int) -> None:
    # Never signal a process group. A scheduler may have launched a running
    # wechat-start.sh, and that process and all of its children must survive.
    child = _sleep_pid(pid, uid)
    if not child:
        raise PolicyError("计划正在执行，暂时无法更改")
    shell_fd = os.pidfd_open(pid)
    try:
        sleep_fd = os.pidfd_open(child)
        try:
            if not _matches(_argv(pid, uid), SCHEDULE) or child != _sleep_pid(pid, uid):
                raise PolicyError("计划状态已变化，请重新检查")
            signal.pidfd_send_signal(shell_fd, signal.SIGTERM)
            try:
                signal.pidfd_send_signal(sleep_fd, signal.SIGTERM)
            except ProcessLookupError:
                pass
        finally:
            os.close(sleep_fd)
    finally:
        os.close(shell_fd)
    for _ in range(25):
        if not _matches(_argv(pid, uid), SCHEDULE):
            return
        time.sleep(0.04)
    raise PolicyError("原计划仍在运行，未创建重复计划")


def _start(settings: dict, session: dict, uid: int) -> None:
    if _find(SCHEDULE, uid):
        raise PolicyError("已有夜间任务，未创建重复计划")
    process = subprocess.Popen(
        [SCHEDULE], env={**session, **_overrides(settings)}, cwd="/config",
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    for _ in range(30):
        if process.poll() is not None:
            break
        if _matches(_argv(process.pid, uid), SCHEDULE) and _sleep_pid(process.pid, uid):
            return
        time.sleep(0.05)
    raise PolicyError("上游夜间计划未进入等待状态，请检查微信桌面")


def _apply(settings: dict, uid: int) -> None:
    existing = _find(SCHEDULE, uid)
    if len(existing) > 1:
        raise PolicyError("检测到多个夜间计划，已暂停变更")
    current = None
    if existing:
        current = _from_env(_environment(existing[0], SCHEDULE, uid, set(ENV_KEYS.values())))
    new = settings if settings["nightly_restart"] else None
    change = current != new
    if change:
        local = time.localtime()
        now = local.tm_hour * 60 + local.tm_min
        if any(item and _in_window(item, now) for item in (current, new)):
            raise PolicyError("处于维护时段或即将停止微信，请在计划启动时间后再修改")
    session = _session(uid, existing) if change and (existing or new) else {}
    # Stage and fsync the new profile before altering a live schedule.
    with tempfile.NamedTemporaryFile("w", dir=PROFILE.parent, delete=False) as f:
        temp = Path(f.name)
        json.dump(settings, f)
        f.flush()
        os.fsync(f.fileno())
    started = stopped = False
    try:
        if change and existing:
            _stop(existing[0], uid)
            stopped = True
        if change and new:
            _start(settings, session, uid)
            started = True
        os.replace(temp, PROFILE)
    except (OSError, PolicyError):
        if started:
            running = _find(SCHEDULE, uid)
            if len(running) == 1:
                _stop(running[0], uid)
        if stopped and not _find(SCHEDULE, uid):
            _start(current, session, uid)
        raise
    finally:
        temp.unlink(missing_ok=True)


def apply(settings: dict) -> dict:
    import fcntl
    settings = validate(settings)
    uid = _uid()
    PROFILE.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (PROFILE.parent / ".policy.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        _apply(settings, uid)
        return status()


def status() -> dict:
    uid = _uid()
    settings = _read()
    schedules = _find(SCHEDULE, uid)
    result = dict(ok=True, settings=settings, running=bool(schedules),
                  timezone=os.environ.get("TZ") or "Asia/Shanghai")
    if len(schedules) > 1:
        result.update(ok=False, error="检测到重复的夜间计划")
    elif schedules and _from_env(_environment(schedules[0], SCHEDULE, uid, set(ENV_KEYS.values()))) != settings:
        result.update(ok=False, error="上游夜间计划与已保存的配置不同")
    return result


def launch(*, desktop_session=False) -> None:
    env = os.environ.copy()
    entrypoint = ENTRYPOINT
    if desktop_session:
        # Existing desktops can opt into the policy through the user-level
        # Openbox autostart without replacing the running container.
        _uid()
        entrypoint = "/scripts/start.sh"
    elif not os.access(ENTRYPOINT, os.X_OK):
        if os.access("/init", os.X_OK):
            os.execve("/init", ["/init"], env)
            return
        raise PolicyError("镜像缺少微信桌面启动程序")
    try:
        env.update(_overrides(_read()))
    except (ValueError, OSError, RecursionError):
        print("Invalid WeChat desktop settings; starting with automation disabled.", file=sys.stderr)
        env.update(ENABLE_WECHAT_AUTO_LOGIN="false", ENABLE_WECHAT_NIGHTLY_RESTART="false")
    os.execve(entrypoint, [entrypoint], env)


def main(argv: list[str]) -> int:
    try:
        if argv in (["launch"], ["session"]):
            launch(desktop_session=argv == ["session"])
            return 0
        if argv == ["status"]:
            result = status()
        elif len(argv) == 2 and argv[0] == "apply" and len(argv[1]) <= 4096:
            try:
                settings = json.loads(base64.b64decode(argv[1], validate=True))
            except (ValueError, RecursionError):
                raise PolicyError("无效的桌面设置") from None
            try:
                validate(settings)
            except ValueError as exc:
                raise PolicyError(str(exc)) from None
            result = apply(settings)
        else:
            raise PolicyError("无效的桌面设置命令")
    except (PolicyError, OSError, ValueError, RecursionError) as exc:
        error = str(exc) if isinstance(exc, PolicyError) else "微信桌面配置读写失败"
        result = dict(ok=False, error=error, running=False, settings={},
                      timezone=os.environ.get("TZ") or "Asia/Shanghai")
    print(json.dumps(result, ensure_ascii=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
