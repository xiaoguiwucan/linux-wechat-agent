#!/usr/bin/env python3
"""Periodic read-only WeChat decrypt + memory ingestion worker."""

from __future__ import annotations

import argparse
import json
import os
import signal
import sqlite3
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

from history_source import Unavailable, files_at, fingerprint, origin_for, selection, stage, validate_plain
from memory_ingest import ingest_memory


STOP = False


def now_iso() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def write_json(path: Path, payload: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    with tmp.open("w", encoding="utf-8") as f:
        json.dump(payload, f, ensure_ascii=False, indent=2)
    tmp.replace(path)


def handle_stop(signum, frame) -> None:  # noqa: ARG001
    global STOP
    STOP = True


def last_status(file: Path) -> dict:
    if file.is_file() and not file.is_symlink() and file.stat().st_size < 128 * 1024:
        try:
            return json.loads(file.read_text("utf8"))
        except (OSError, ValueError):
            pass
    return {}


def run_once(args) -> dict:
    started = time.time()
    result = {"ok": False, "started_at": now_iso(), "interval_seconds": args.interval}
    try:
        selected = selection(args.runtime_dir)
        if not selected:
            raise Unavailable("disabled")
        source = origin_for(args)
        signature = files_at(source.directory)
        stamp = fingerprint(source, signature, selected)
        previous = last_status(args.status_file)
        if (not args.force_refresh and previous.get("ok") and previous.get("snapshot") == stamp
                and args.memory_db.is_file() and args.memory_db.stat().st_size > 0
                and previous.get("archive_inode") == args.memory_db.stat().st_ino):
            result.update(ok=True, state="ready", snapshot=stamp, unchanged=True,
                          archive_inode=previous["archive_inode"], ingest=previous.get("ingest", {}))
            if result["ingest"].get("unverified_groups"):
                result["state"] = "identity_pending"
        else:
            # The original authorized adapter operates on a stable copy only.
            # No fallback to another account, extraction, or partial publish.
            with stage(source, signature, args.runtime_dir / "wechat-decrypt" / "staging") as frozen:
                readable = frozen
                if not source.plaintext:
                    from decrypt_sync import refresh_decrypted
                    # Keep all derivative files under the private temp directory.
                    readable = frozen.parent / "view"
                    refresh = refresh_decrypted(
                        source_db_dir=frozen, decrypted_dir=readable, keys_file=args.keys_file,
                        state_file=frozen.parent / "view-state.json", force=True,
                    )
                    if refresh.get("failed"):
                        raise Unavailable("invalid_snapshot")
                validate_plain(readable)
                if selection(args.runtime_dir) != selected:
                    raise Unavailable("snapshot_changed")
                ingest = ingest_memory(readable, args.memory_db, selected_groups=selected)
            result.update(ok=True, state="ready", snapshot=stamp, unchanged=False,
                          archive_inode=args.memory_db.stat().st_ino,
                          ingest={k: ingest[k] for k in ("chats", "messages", "matched_groups", "changed_rows", "unverified_groups")})
            if ingest["unverified_groups"]:
                result["state"] = "identity_pending"
            # Media updates are isolated from text sync. An authorized export
            # never starts network requests or consults a live media directory.
            if not source.plaintext and args.config_file.is_file():
                try:
                    from media_sync import sync_media
                    sync_media(args)
                    result["media"] = "ready"
                except Exception:
                    result["media"] = "unavailable"
    except Unavailable as exc:
        result["state"] = exc.args[0]
        result["ok"] = result["state"] == "disabled"
    except (OSError, sqlite3.Error, ValueError, RuntimeError):
        result["state"] = "source_error"
    result.update(finished_at=now_iso(), elapsed_seconds=round(time.time() - started, 3))
    return result


def parse_args(argv: list[str] | None = None):
    parser = argparse.ArgumentParser(description="Run periodic WeChat memory sync")
    parser.add_argument("--interval", type=float, default=5.0, help="Polling interval seconds")
    parser.add_argument("--source-db-dir", type=Path, default=Path("config/xwechat_files/PLEASE_SET_WECHAT_ACCOUNT_DIR/db_storage"))
    parser.add_argument("--decrypted-dir", type=Path, default=Path("runtime/wechat-decrypt/decrypted"))
    parser.add_argument("--keys-file", type=Path, default=Path("runtime/wechat-decrypt/keys/all_keys.json"))
    parser.add_argument("--decrypt-state-file", type=Path, default=Path("runtime/wechat-decrypt/sync_state.json"))
    parser.add_argument("--memory-db", type=Path, default=Path("runtime/memory/wechat_memory.sqlite"))
    parser.add_argument("--status-file", type=Path, default=Path("runtime/memory/sync_status.json"))
    parser.add_argument("--wechat-base-dir", type=Path, default=Path("config/xwechat_files/PLEASE_SET_WECHAT_ACCOUNT_DIR"))
    parser.add_argument("--runtime-dir", type=Path, default=Path("runtime"))
    parser.add_argument("--media-dir", type=Path, default=Path("runtime/media"))
    parser.add_argument("--config-file", type=Path, default=Path("runtime/wechat-decrypt/config.json"))
    parser.add_argument("--prefer-full-images", action="store_true", help="Prefer full image .dat over thumbnails")
    parser.add_argument("--once", action="store_true", help="Run one cycle and exit")
    parser.add_argument("--force-refresh", action="store_true", help="Refresh all decrypted copies this run")
    return parser.parse_args(argv)


def resolve_args(args):
    root = Path.cwd()
    for key in (
        "source_db_dir",
        "decrypted_dir",
        "keys_file",
        "decrypt_state_file",
        "memory_db",
        "status_file",
        "wechat_base_dir",
        "runtime_dir",
        "media_dir",
        "config_file",
    ):
        value = getattr(args, key)
        if not value.is_absolute():
            setattr(args, key, root / value)
    args.prefer_thumbnails = False
    return args


def main(argv: list[str] | None = None) -> int:
    os.umask(0o077)
    args = resolve_args(parse_args(argv))
    signal.signal(signal.SIGTERM, handle_stop)
    signal.signal(signal.SIGINT, handle_stop)

    previous = None
    reported = 0.0
    while not STOP:
        try:
            status = run_once(args)
        except Exception:
            status = {"ok": False, "finished_at": now_iso(), "interval_seconds": args.interval,
                      "state": "source_error"}
        # Do not print private paths, message data, usernames or adapter output.
        mark = (status["state"], status.get("snapshot"))
        if args.once or mark != previous or time.monotonic() - reported >= 60:
            try:
                write_json(args.status_file, status)
                print(json.dumps({"state": status["state"], "ok": status["ok"]}), flush=True)
                previous, reported = mark, time.monotonic()
            except OSError:
                print("history status could not be persisted", file=sys.stderr, flush=True)
                status["ok"] = False

        if args.once:
            return 0 if status.get("ok") else 1
        deadline = time.time() + max(args.interval, 1.0)
        while not STOP and time.time() < deadline:
            time.sleep(min(0.25, deadline - time.time()))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
