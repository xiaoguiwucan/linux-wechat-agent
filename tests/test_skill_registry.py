"""Isolated registry checks. No external services or installed skills are used."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from agent_console import app


class RegistryTests(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(TemporaryDirectory()))
        connect = app.db_connect

        def tracked_connection(*args, **kwargs):
            conn = connect(*args, **kwargs)
            self.addCleanup(conn.close)
            return conn

        self.enterContext(patch.multiple(
            app, AI_DB=root / "ai.db", MEMORY_DB=root / "memory.db",
            BUILTIN_SKILLS_DIR=root / "builtin", CONFIG_FILE=root / "config.json",
            db_connect=tracked_connection,
        ))
        self.root = root

    def test_refresh_and_lookup_preserve_disabled_state_and_update_time(self):
        with patch.object(app, "now_iso", return_value="2026-01-01T00:00:00Z"):
            app.ensure_builtin_skill_packages()
            self.assertTrue(app.skill_by_id("web-search")["enabled"])
            saved = app.set_skill_enabled("web-search", False)["skill"]
        with patch.object(app, "now_iso", return_value="2026-01-02T00:00:00Z"):
            fresh = next(s for s in app.skills_rows() if s["skill_id"] == "web-search")
            self.assertFalse(fresh["enabled"])
            self.assertEqual(fresh["updated_at"], saved["updated_at"])
            self.assertFalse(app.skill_by_id("web-search")["enabled"])
            app.set_skill_enabled("web-search", True)
            self.assertTrue(app.skill_by_id("web-search")["enabled"])

    def test_updated_builtin_manifest_does_not_override_manual_disable(self):
        path = self.root / "sample"
        manifest = {"name": "sample", "skill_id": "sample"}
        app.upsert_skill_registry(manifest, path, source="builtin", enabled=True)
        app.set_skill_enabled("sample", False)
        saved = app.upsert_skill_registry(dict(manifest, version="2"), path, source="builtin", enabled=True)
        self.assertFalse(saved["enabled"])
        self.assertEqual(saved["version"], "2")
        self.assertTrue(app.upsert_skill_registry(manifest, path, source="imported", enabled=True)["enabled"])

    def test_public_results_omit_secret_branches_without_overwriting_private_values(self):
        path = self.root / "imported"
        path.mkdir()
        (path / "SKILL.md").write_text("internal-sample", encoding="utf-8")
        config = {
            "headers": [{"X-Api-Key": "secret-sample", "Accept": "json"}],
            "samplePassword": "secret-sample",
            "custom": {"settings": {"access_token": "secret-sample"}},
            "endpoint": "https://example.invalid/?key=secret-sample",
            "safe": {"interval": 30},
            "max_tokens": 300,
        }
        manifest = {
            "skill_id": "sample", "name": "sample", "config": config,
            "metadata": {"body_preview": "secret-sample", "has_scripts": True},
        }
        public = app.upsert_skill_registry(manifest, path, source="imported", enabled=False)
        self.assertEqual(public["config"], {"safe": {"interval": 30}, "max_tokens": 300})
        self.assertEqual(public["metadata"], {"has_scripts": True})
        self.assertNotIn("secret-sample", json.dumps(public))
        self.assertNotIn("skill_md", public)
        self.assertNotIn("path", public)
        self.assertNotIn("secret-sample", json.dumps(app.set_skill_enabled("sample", True)))
        app.update_skill_config("sample", {"config": dict(public["config"], max_tokens=500)})
        private = app.skill_by_id("sample", include_body=True)
        self.assertEqual(private["config"], dict(config, max_tokens=500))
        self.assertEqual(private["skill_md"], "internal-sample")

    def test_image_and_search_keys_survive_public_config_round_trip(self):
        app.ensure_builtin_skill_packages()
        for skill_id, key in (("web-search", "tavily_api_key"), ("image-understanding", "api_key")):
            with self.subTest(skill=skill_id):
                public = app.update_skill_config(skill_id, {"config": {key: "demo"}})["skill"]
                self.assertTrue(public["config"][key + "_configured"])
                self.assertNotIn("demo", json.dumps(public))
                app.update_skill_config(skill_id, {"config": public["config"]})
                self.assertEqual(app.skill_by_id(skill_id)["config"][key], "demo")
