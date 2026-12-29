"""Exercise console policy checks without touching Docker or a real account."""

import base64
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from agent_console import app


class DesktopSettingsTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(self.enterContext(TemporaryDirectory()))
        self.enterContext(patch.object(app, "CONFIG_FILE", self.tmp / "config.json"))
        self.enterContext(patch.object(app, "LOGIN_GUARD_STATE_FILE", self.tmp / "guard.json"))
        self.settings = dict(auto_login=True, nightly_restart=True, delay_seconds=3,
                             stop_time="04:00", start_time="04:05")

    def test_new_config_and_disabled_guard_cannot_be_forced(self):
        self.assertFalse(app.read_config()["login_guard"]["enabled"])
        with patch.object(app, "login_guard_sync_probe") as probe, \
             patch.object(app, "run_wechat_controller") as controller, \
             patch.object(app, "login_guard_notify") as notify:
            result = app.login_guard_once(force_action=True, force_notify=True)
            self.assertEqual(result["reason"], "disabled")
            probe.assert_not_called()
            controller.assert_not_called()
            notify.assert_not_called()

    def test_guard_requires_explicit_inactive_policy(self):
        for policy in [{"ok": False}, {"ok": True, "running": True, "settings": self.settings},
                       {"ok": True, "settings": dict(self.settings, nightly_restart=False)},
                       {"ok": True, "settings": dict(self.settings, auto_login=False)}]:
            with self.subTest(policy=policy), patch.object(app, "desktop_settings", return_value=policy):
                with self.assertRaises(ValueError):
                    app.save_config({"login_guard": {"enabled": True}})
                self.assertFalse(app.CONFIG_FILE.exists())

    def test_saving_desktop_requires_guard_off_and_only_allowed_keys(self):
        off = dict(self.settings, auto_login=False, nightly_restart=False)
        status = {"ok": True, "settings": off, "running": False}
        with patch.object(app, "desktop_helper", return_value=status) as helper:
            app.save_config({"login_guard": {"enabled": True}})
            helper.reset_mock()
            with self.assertRaises(ValueError):
                app.save_desktop_settings(self.settings)
            with self.assertRaises(ValueError):
                app.save_desktop_settings(dict(off, command="id"))
            helper.assert_not_called()
            app.save_config({"login_guard": {"enabled": False}})
            helper.return_value = {"ok": True, "settings": self.settings, "running": True}
            self.assertTrue(app.save_desktop_settings(self.settings)["running"])
            name, argv = helper.call_args.args
            self.assertEqual((name, argv[0]), ("desktop_policy", "apply"))
            self.assertEqual(json.loads(base64.b64decode(argv[1])), self.settings)

    def test_docker_helper_uses_unprivileged_argv_and_no_command_echo(self):
        with patch.object(app, "docker_api_request", return_value=(201, {"Id": "1"})) as docker, \
             patch.object(app, "docker_exec_start", return_value='{"ok": true}') as start, \
             patch.dict(os.environ, WECHAT_DESKTOP_UID="1234"):
            self.assertTrue(app.desktop_settings()["ok"])
            payload = docker.call_args.args[2]
            self.assertEqual(payload["User"], "1234")
            self.assertEqual(payload["Cmd"], ["/usr/bin/python3", "-I", "-B",
                                              "/opt/wechat-controller/desktop_policy.py", "status"])
            start.return_value = "private diagnostics"
            self.assertNotIn("private", str(app.lookup_wechat_popup({"name": "private"})))
            with self.assertRaises(ValueError):
                app.desktop_helper("../anything", [])
            with patch.dict(os.environ, WECHAT_DESKTOP_UID="0"), self.assertRaises(ValueError):
                app.desktop_settings()
