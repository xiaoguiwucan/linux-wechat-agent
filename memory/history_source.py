"""Staging boundary for the optional, authorized history provider.

No login discovery, key acquisition or fallback to a different account.
Only a stable, private, temporary file set may reach the existing importer.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import sqlite3
import tempfile
from contextlib import closing, contextmanager
from pathlib import Path
from typing import NamedTuple


class Unavailable(Exception):
    """Only a short code is exported by the service, never a path or credential."""


class Origin(NamedTuple):
    directory: Path
    plaintext: bool
    identity: str


def selection(runtime: Path) -> dict[str, tuple[str, int]]:
    path = runtime / "workspace" / "workspace.sqlite3"
    if not path.is_file() or path.is_symlink():
        return {}
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=2)) as db:
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA trusted_schema=OFF")
        if not db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='history_settings'").fetchone():
            return {}
        return {title: (bound, days) for title, bound, days in db.execute(
            "SELECT chat,archive_chat,lookback_days FROM history_settings WHERE enabled=1 "
            "AND mode IN ('auto','archive') AND lookback_days BETWEEN 1 AND 365"
        )}


def origin_for(args) -> Origin:
    # An administrator may supply an existing authorized SQLite export. Do
    # not use the worker's previous cache as a different account's input.
    given = args.runtime_dir / "memory" / "source"
    if given.exists() and not given.is_symlink() and (given / "message").is_dir():
        return Origin(given, True, "authorized_export")
    source = args.source_db_dir
    if source.parent.name == "PLEASE_SET_WECHAT_ACCOUNT_DIR":
        root = source.parent.parent
        choices = [p / "db_storage" for p in root.iterdir() if p.is_dir() and not p.is_symlink()
                   and (p / "db_storage" / "message").is_dir()] if root.is_dir() else []
        if len(choices) > 1:
            raise Unavailable("ambiguous_account")
        if not choices:
            raise Unavailable("waiting_for_account")
        if not args.keys_file.is_file():
            raise Unavailable("waiting_for_access")
        # No silent account selection if credentials were supplied.
        raise Unavailable("waiting_for_account")
    if not source.is_dir() or source.is_symlink() or source.parent.is_symlink():
        raise Unavailable("missing_source")
    if not args.keys_file.is_file() or args.keys_file.is_symlink() or not args.keys_file.stat().st_size:
        raise Unavailable("waiting_for_access")
    return Origin(source, False, hashlib.sha256(str(source).encode()).hexdigest())


def files_at(base: Path) -> dict[str, tuple[int, int, int]]:
    files = {}
    for folder, pattern in (("message", r"message_[0-9]+\.db"), ("contact", r"contact\.db"),
                            ("session", r"session\.db")):
        directory = base / folder
        if directory.is_symlink():
            raise Unavailable("missing_source")
        if not directory.is_dir():
            continue
        for p in sorted(directory.iterdir()):
            if not re.fullmatch(pattern + r"(?:-wal)?", p.name):
                continue
            if p.is_symlink() or not p.is_file():
                raise Unavailable("missing_source")
            st = p.stat()
            files[p.relative_to(base).as_posix()] = (st.st_ino, st.st_size, st.st_mtime_ns)
    if not any(k.startswith("message/") and k.endswith(".db") for k in files):
        raise Unavailable("missing_source")
    return files


def fingerprint(origin: Origin, signature: dict, selected: dict) -> str:
    encoded = json.dumps(["history-identity-v1", origin.identity, signature, selected], sort_keys=True).encode()
    return hashlib.sha256(encoded).hexdigest()


@contextmanager
def stage(origin: Origin, signature: dict, cache: Path):
    cache.mkdir(parents=True, exist_ok=True, mode=0o700)
    if cache.is_symlink() or not cache.is_dir():
        raise Unavailable("missing_source")
    with tempfile.TemporaryDirectory(prefix="history-", dir=cache) as temp:
        root = Path(temp) / "source"
        root.mkdir(mode=0o700)
        for rel in signature:
            p = origin.directory / rel
            if p.is_symlink() or p.parent.is_symlink():
                raise Unavailable("snapshot_changed")
            target = root / rel
            target.parent.mkdir(mode=0o700, exist_ok=True)
            # Never attach or write to the live database. The companion WAL
            # is copied in the same pass. SQLite reconstructs SHM privately.
            fd = os.open(p, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
            with os.fdopen(fd, "rb") as source, target.open("xb") as out:
                shutil.copyfileobj(source, out, length=1024 * 1024)
            target.chmod(0o600)
            if target.stat().st_size != signature[rel][1]:
                raise Unavailable("snapshot_changed")
        if files_at(origin.directory) != signature:
            raise Unavailable("snapshot_changed")
        yield root


def validate_plain(root: Path) -> None:
    for rel in files_at(root):
        if not rel.endswith(".db"):
            continue
        path = root / rel
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=4)) as db:
            db.execute("PRAGMA trusted_schema=OFF")
            db.execute("PRAGMA query_only=ON")
            if db.execute("PRAGMA quick_check(1)").fetchone() != ("ok",):
                raise Unavailable("invalid_snapshot")
            if rel.startswith("message/") and not db.execute(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='Name2Id'"
            ).fetchone():
                raise Unavailable("invalid_snapshot")
