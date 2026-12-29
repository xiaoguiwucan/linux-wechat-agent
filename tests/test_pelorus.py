"""Exercise the wire contract against a local fake, without touching WeChat."""

import base64
import json
import os
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from unittest.mock import patch

from agent_console.pelorus import PelorusClient, PelorusError


class FakeSelkies(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        self.server.requests.append(
            (self.command, self.path, self.headers.get("Authorization"), json.loads(raw) if raw else None)
        )
        if not self.server.responses:
            return  # connection drops without confirming the action
        code, payload = self.server.responses.pop(0)
        self.send_response(code)
        if code == 307:
            self.send_header("Location", "/wrong-origin")
        self.end_headers()
        self.wfile.write(payload if isinstance(payload, bytes) else json.dumps(payload).encode())

    do_POST = do_GET


class PelorusTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = HTTPServer(("127.0.0.1", 0), FakeSelkies)
        thread = threading.Thread(target=cls.server.serve_forever, args=(0.01,), daemon=True)
        thread.start()
        cls.addClassCleanup(cls.server.server_close)
        cls.addClassCleanup(thread.join)
        cls.addClassCleanup(cls.server.shutdown)
        cls.url = f"http://127.0.0.1:{cls.server.server_port}/wechat/"

    def setUp(self):
        self.server.requests = []
        self.server.responses = []
        self.client = PelorusClient(self.url, "abc", "secret")

    def test_private_origin_reads_and_file_credentials(self):
        self.server.responses = [
            (200, {"wm": True, "windows": [{"id": 7, "app_id": "wechat"}]}),
            (200, {"id": 7, "tree": {"name": "微信"}}),
            (200, {"tools": [{"name": "click"}]}),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            secret = Path(tmp) / "secret"
            secret.write_bytes(b"secret\r\n")
            env = {
                "PELORUS_BASE_URL": self.url + "api/pelorus/",
                "PELORUS_PASSWORD_FILE": str(secret),
                "PELORUS_PASSWORD": "shadowed",
                "PELORUS_TIMEOUT": "1.75",
            }
            with patch.dict(os.environ, env, clear=True):
                client = PelorusClient.from_env()
                self.assertEqual(client.timeout, 1.75)
                self.assertEqual(PelorusClient.from_env(timeout=2).timeout, 2)
        self.assertEqual(client.desktop()["windows"][0]["id"], 7)
        self.assertEqual(client.tree(7)["tree"]["name"], "微信")
        self.assertEqual(client.tools(), [{"name": "click"}])
        auth = "Basic " + base64.b64encode(b"abc:secret").decode()
        self.assertEqual(self.server.requests, [
            ("GET", self.url_path(path), auth, None)
            for path in ("desktop", "window/7/tree", "tools")
        ])

    @staticmethod
    def url_path(route):
        return "/wechat/api/pelorus/" + route

    def test_actions_use_pelorus_contract(self):
        self.server.responses = [(200, {"status": "ok"})] + [
            (200, {"failed": False, "text": "ok", "image": None})
        ] * 3
        self.client.focus(25)
        self.client.click(100, 88)
        self.client.key("ctrl+a")
        self.client.type_text("测试\n中文", replace=True)
        self.assertEqual([(method, path, body) for method, path, _, body in self.server.requests], [
            ("POST", self.url_path("window/25/activate"), {}),
            ("POST", self.url_path("tool"), {"name": "click", "arguments": {"at": [100, 88]}}),
            ("POST", self.url_path("tool"), {"name": "key", "arguments": {"keys": "ctrl+a"}}),
            ("POST", self.url_path("tool"), {"name": "type", "arguments": {
                "text": "测试\n中文", "replace": True,
            }}),
        ])

    def test_ambiguous_actions_are_never_replayed_or_logged(self):
        for status, payload in [
            (200, {"failed": True, "text": "private message"}),
            (200, {"text": "missing success flag"}),
            (200, b"<html>private message</html>"),
            (307, {}),
            (401, {}),
            (503, {"error": "private message"}),
            (None, None),
        ]:
            with self.subTest(status=status, payload=payload):
                self.server.requests.clear()
                self.server.responses = [(status, payload)] if status else []
                with self.assertRaises(PelorusError) as caught:
                    self.client.type_text("private message")
                self.assertTrue(caught.exception.uncertain)
                self.assertEqual(caught.exception.status, status if status != 200 else None)
                self.assertNotIn("private", str(caught.exception))
                self.assertNotIn("secret", str(caught.exception))
                self.assertEqual(len(self.server.requests), 1)

    def test_invalid_or_unavailable_desktop(self):
        self.server.responses = [(200, {"wm": False}), (200, {"id": 9, "tree": {}}), (409, {})]
        with self.assertRaises(PelorusError):
            self.client.desktop()
        with self.assertRaises(PelorusError):
            self.client.tree(7)
        with self.assertRaises(PelorusError) as caught:
            self.client.tree(7)
        self.assertEqual(caught.exception.status, 409)
        self.assertFalse(caught.exception.uncertain)

    def test_invalid_configuration_and_actions_rejected_locally(self):
        for url in ["//example.com", "http://user:pw@host", "http://host/?token=secret"]:
            with self.assertRaises(PelorusError):
                PelorusClient(url, "abc", "secret")
        with patch.dict(os.environ, {}, clear=True), self.assertRaises(PelorusError):
            PelorusClient.from_env()
        with self.assertRaises(PelorusError):
            PelorusClient(self.url, "abc", "secret", timeout=float("nan"))
        with self.assertRaises(PelorusError):
            self.client.tool("shell")
        with self.assertRaises(PelorusError):
            self.client.window(-1, "activate")
        with self.assertRaises(PelorusError):
            self.client.window(1, "../unknown")
        self.assertEqual(self.server.requests, [])


if __name__ == "__main__":
    unittest.main()
