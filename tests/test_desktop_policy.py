"""Desktop policy tests use disposable profiles and simulated Linux processes."""
from __future__ import annotations

import base64
from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, call, patch

from agent_console import desktop_policy as policy


def example(**values):
    return dict({"auto_login": True, "nightly_restart": True, "stop_time": "04:00",
                 "start_time": "04:05", "delay_seconds": 3}, **values)


class DesktopPolicyTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.profile = self.tmp / "desktop.json"
        self.enterContext(patch.object(policy, "PROFILE", self.profile))
        self.enterContext(patch.object(policy, "PROC", self.tmp))
        self.enterContext(patch.object(policy, "_uid", return_value=1000))
        self.enterContext(patch.dict(os.environ, {"PUID": "1000", "PASSWORD": "sensitive",
                                                  "TZ": "Asia/Shanghai"}, clear=True))
        self.enterContext(patch.object(policy.time, "localtime",
                                       return_value=SimpleNamespace(tm_hour=12, tm_min=0)))

    def test_exact_policy_types_and_gap(self):
        for changes in [dict(auto_login="true"), dict(nightly_restart=1), dict(delay_seconds=True),
                        dict(delay_seconds=0), dict(delay_seconds=61), dict(delay_seconds=3.0),
                        dict(stop_time="00:60"), dict(start_time="04:01"), dict(stop_time="04:05"),
                        dict(start_time="16:01"), dict(stop_time="4:00"), dict(stop_time="24:00"),
                        dict(start_time="09:00\n"), dict(start_time="０９:00"),
                        dict(arbitrary="value")]:
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                policy.validate(example(**changes))
        for invalid in ([], None, {}, {"auto_login":True}):
            with self.assertRaises(ValueError):
                policy.validate(invalid)
        for values in [example(), example(start_time="16:00", delay_seconds=60),
                       example(stop_time="23:59", start_time="00:01", delay_seconds=1)]:
            self.assertEqual(policy.validate(values), values)

    def test_environment_then_saved_profile(self):
        status = policy.status()
        self.assertTrue(status["ok"])
        self.assertFalse(status["running"])
        self.assertEqual(status["timezone"], "Asia/Shanghai")
        self.assertEqual(status["settings"], example(auto_login=False, nightly_restart=False,
                                                      stop_time="23:30", start_time="01:30"))
        os.environ.update(policy._overrides(example()))
        self.assertEqual(policy.status()["settings"], example())
        self.profile.write_text(json.dumps(example(delay_seconds=10)))
        self.assertEqual(policy.status()["settings"]["delay_seconds"], 10)

    def test_launch_has_only_allowed_overrides(self):
        self.profile.write_text(json.dumps(example()))
        with patch.object(policy.os, "access", return_value=True), patch.object(policy.os, "execve") as execute:
            policy.launch()
            path, argv, env = execute.call_args.args
        self.assertEqual((path, argv), ("/wechat-container-start", ["/wechat-container-start"]))
        self.assertEqual(env, {**os.environ, **policy._overrides(example())})
        self.profile.write_text(json.dumps(example(PATH="/tmp/untrusted")))
        with patch.object(policy.os, "access", return_value=True), patch.object(policy.os, "execve") as execute, \
             patch("sys.stderr", new_callable=io.StringIO):
            policy.launch()
            env = execute.call_args.args[-1]
        self.assertNotIn("PATH", env)
        self.assertEqual(env["ENABLE_WECHAT_AUTO_LOGIN"], "false")
        self.assertEqual(env["ENABLE_WECHAT_NIGHTLY_RESTART"], "false")

    def test_existing_desktop_session_uses_upstream_start_script(self):
        self.profile.write_text(json.dumps(example()))
        with patch.object(policy.os, "execve") as execute:
            self.assertEqual(policy.main(["session"]), 0)
            self.assertEqual(execute.call_args.args, ("/scripts/start.sh", ["/scripts/start.sh"],
                                                     {**os.environ, **policy._overrides(example())}))
        policy._uid.assert_called_once()

    def test_no_shell_or_script_argument_matches(self):
        self.assertTrue(policy._matches(["/bin/bash", policy.START], policy.START))
        self.assertTrue(policy._matches([policy.SCHEDULE], policy.SCHEDULE))
        for raw in [["python3", policy.SCHEDULE], ["bash", "-c", policy.SCHEDULE],
                    ["bash", policy.SCHEDULE, "--now"], ["bash", policy.START],
                    ["/tmp/bash", policy.SCHEDULE], ["sleep", "100"]]:
            self.assertFalse(policy._matches(raw, policy.SCHEDULE))

    def test_environment_allowlist(self):
        (self.tmp / "18").mkdir()
        (self.tmp / "18" / "environ").write_bytes(
            b"DISPLAY=:20\x00USER=ubuntu\x00DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/test\x00"
            b"PASSWORD=hidden\x00PATH=/tmp/untrusted\x00LD_PRELOAD=/tmp/untrusted\x00")
        with patch.object(policy, "_find", return_value=[18]), \
             patch.object(policy, "_argv", return_value=["/bin/bash", policy.START]):
            session = policy._session(1000, [])
        self.assertEqual(session["DISPLAY"], ":20")
        self.assertNotIn("PASSWORD", session)
        self.assertNotIn("LD_PRELOAD", session)
        self.assertNotIn("/tmp/untrusted", session.values())
        with patch.object(policy, "_find", return_value=[]), self.assertRaises(policy.PolicyError):
            policy._session(1000, [])

    def test_schedule_spawn_only_passes_settings_and_session(self):
        child = Mock(pid=31)
        child.poll.return_value = None
        with patch.object(policy, "_find", return_value=[]), \
             patch.object(policy, "_argv", return_value=["bash", policy.SCHEDULE]), \
             patch.object(policy, "_sleep_pid", return_value=32), \
             patch.object(policy.subprocess, "Popen", return_value=child) as popen:
            policy._start(example(), {"DISPLAY": ":20"}, 1000)
            popen.assert_called_once_with([policy.SCHEDULE], env={"DISPLAY": ":20", **policy._overrides(example())},
                                         cwd="/config", stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                         stderr=subprocess.DEVNULL, start_new_session=True)

    def test_schedule_stop_only_signals_sleep_and_exact_shell(self):
        with patch.object(policy, "_sleep_pid", return_value=32), \
             patch.object(policy, "_argv", side_effect=[["bash", policy.SCHEDULE], []]), \
             patch.object(policy.os, "pidfd_open", side_effect=[41, 42], create=True) as op, \
             patch.object(policy.signal, "pidfd_send_signal", create=True) as kill, \
             patch.object(policy.os, "close"):
            policy._stop(31, 1000)
            self.assertEqual(op.call_args_list, [call(31), call(32)])
            self.assertEqual(kill.call_args_list, [call(41, policy.signal.SIGTERM), call(42, policy.signal.SIGTERM)])
        with patch.object(policy, "_sleep_pid", return_value=32), \
             patch.object(policy, "_argv", return_value=["bash", policy.START]), \
             patch.object(policy.os, "pidfd_open", side_effect=[41, 42], create=True), \
             patch.object(policy.signal, "pidfd_send_signal", create=True) as kill, \
             patch.object(policy.os, "close"):
            with self.assertRaises(policy.PolicyError):
                policy._stop(31, 1000)
            kill.assert_not_called()

    def test_apply_replaces_scheduler_for_auto_login_change_and_is_idempotent(self):
        old = example(auto_login=False)
        with patch.object(policy, "_find", return_value=[92]), \
             patch.object(policy, "_environment", return_value=policy._overrides(old)) as process_env, \
             patch.object(policy, "_session", return_value={"DISPLAY": ":20"}), \
             patch.object(policy, "_stop") as stop, patch.object(policy, "_start") as start:
            policy._apply(example(), 1000)
            self.assertEqual(policy._read(), example())
            process_env.return_value = policy._overrides(example())
            policy._apply(example(), 1000)
            stop.assert_called_once_with(92, 1000)
            start.assert_called_once_with(example(), {"DISPLAY": ":20"}, 1000)
            self.assertTrue(policy.status()["running"])

    def test_no_duplicate_or_in_window_reconfiguration(self):
        schedule = example(stop_time="23:59", start_time="00:04")
        for minute in [1438, 1439, 0, 1, 4]:
            self.assertTrue(policy._in_window(schedule, minute))
        self.assertFalse(policy._in_window(schedule, 5))
        with patch.object(policy, "_find", return_value=[92, 93]), patch.object(policy, "_stop") as stop:
            with self.assertRaises(policy.PolicyError):
                policy._apply(example(), 1000)
            stop.assert_not_called()
        with patch.object(policy, "_find", return_value=[92]), \
             patch.object(policy, "_environment", return_value=policy._overrides(example(stop_time="11:59", start_time="12:02"))), \
             patch.object(policy, "_stop") as stop:
            with self.assertRaises(policy.PolicyError):
                policy._apply(example(nightly_restart=False), 1000)
            stop.assert_not_called()
        self.assertFalse(self.profile.exists())

    def test_apply_failure_preserves_file_and_restores_old_schedule(self):
        old = example(delay_seconds=4)
        self.profile.write_text(json.dumps(old))
        with patch.object(policy, "_find", side_effect=[[92], []]), \
             patch.object(policy, "_environment", return_value=policy._overrides(old)), \
             patch.object(policy, "_session", return_value={"DISPLAY": ":20"}), \
             patch.object(policy, "_stop"), \
             patch.object(policy, "_start", side_effect=[policy.PolicyError("failure"), None]) as start:
            with self.assertRaises(policy.PolicyError):
                policy._apply(example(), 1000)
            self.assertEqual(start.call_args_list[-1].args[0], old)
            self.assertEqual(policy._read(), old)

    def test_cli_validates_before_running_and_never_echoes_password(self):
        encoded = base64.b64encode(json.dumps(example()).encode()).decode()
        with patch.object(policy, "apply", return_value=policy.status()) as apply, redirect_stdout(io.StringIO()) as out:
            self.assertEqual(policy.main(["apply", encoded]), 0)
            self.assertEqual(policy.main(["apply", "sensitive"]), 1)
            apply.assert_called_once_with(example())
            self.assertNotIn("sensitive", out.getvalue())
            self.assertTrue(json.loads(out.getvalue().splitlines()[0])["ok"])
            self.assertFalse(json.loads(out.getvalue().splitlines()[1])["ok"])
