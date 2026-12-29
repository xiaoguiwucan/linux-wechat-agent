"""Direct, single-attempt client for the Selkies /api/pelorus controller API.

Keep Basic credentials on the private Compose network, or use a verified HTTPS
origin. Never replay a desktop action, including after an ambiguous response.
"""

from __future__ import annotations

import base64
import http.client
import json
import math
import os
from pathlib import Path
from urllib.parse import urlsplit


class PelorusError(RuntimeError):
    """A safe-to-log error. Response bodies may contain private desktop text."""

    def __init__(self, message: str, *, status: int | None = None, uncertain: bool = False):
        super().__init__(message)
        self.status = status
        self.uncertain = uncertain


def _window_id(value: int) -> int:
    if type(value) is not int or not 0 <= value <= 0xFFFFFFFF:
        raise PelorusError("Pelorus 窗口 ID 无效")
    return value


class PelorusClient:
    """Use root URLs or a Selkies subfolder, e.g. https://host/wechat/."""

    MAX_RESPONSE = 8 * 1024 * 1024

    def __init__(self, base_url: str, user: str, password: str, timeout: float = 5.0):
        try:
            parsed = urlsplit(base_url)
            self._host = parsed.hostname
            self._port = parsed.port
            self.timeout = float(timeout)
        except (ValueError, TypeError):
            raise PelorusError("Pelorus 地址或超时时间无效") from None
        if (parsed.scheme not in ("http", "https") or not self._host
                or parsed.username is not None or parsed.query or parsed.fragment
                or not math.isfinite(self.timeout) or self.timeout <= 0):
            raise PelorusError("Pelorus 地址或超时时间无效")
        if not user or ":" in user or not password:
            raise PelorusError("请配置 Pelorus 网页认证用户名和密码")
        self._connection = (http.client.HTTPSConnection if parsed.scheme == "https"
                            else http.client.HTTPConnection)
        self._prefix = parsed.path.rstrip("/").removesuffix("/api/pelorus") + "/api/pelorus"
        credentials = base64.b64encode(f"{user}:{password}".encode("utf-8")).decode("ascii")
        self._auth = f"Basic {credentials}"

    @classmethod
    def from_env(cls, timeout: float | None = None) -> PelorusClient:
        password = os.getenv("PELORUS_PASSWORD", "")
        secret_file = os.getenv("PELORUS_PASSWORD_FILE")
        if secret_file:
            try:
                password = Path(secret_file).read_text(encoding="utf-8").rstrip("\r\n")
            except (OSError, ValueError):
                raise PelorusError("无法读取 Pelorus 密码文件") from None
        return cls(
            os.getenv("PELORUS_BASE_URL", "http://wechat-selkies:3000"),
            os.getenv("PELORUS_USER") or "abc",
            password,
            timeout if timeout is not None else os.getenv("PELORUS_TIMEOUT", "5"),
        )

    def _request(self, path: str, data: dict | None = None) -> dict:
        # http.client makes one direct request, without redirects or environment proxies.
        writing = data is not None
        headers = {"Authorization": self._auth, "Accept": "application/json"}
        connection = self._connection(self._host, self._port, timeout=self.timeout)
        try:
            body = None
            if writing:
                body = json.dumps(data, ensure_ascii=False, allow_nan=False).encode("utf-8")
                headers["Content-Type"] = "application/json"
            connection.request("POST" if writing else "GET", self._prefix + path, body, headers)
            response = connection.getresponse()
            if response.status != 200:
                raise PelorusError(
                    f"Pelorus HTTP {response.status}", status=response.status, uncertain=writing
                )
            raw = response.read(self.MAX_RESPONSE + 1)
            if len(raw) > self.MAX_RESPONSE:
                raise PelorusError("Pelorus 响应过大", uncertain=writing)
            result = json.loads(raw)
        except (OSError, http.client.HTTPException):
            raise PelorusError("Pelorus 连接失败或超时", uncertain=writing) from None
        except (ValueError, TypeError, RecursionError):
            raise PelorusError("Pelorus 请求或响应格式无效", uncertain=writing) from None
        finally:
            connection.close()
        if not isinstance(result, dict):
            raise PelorusError("Pelorus 响应格式无效", uncertain=writing)
        return result

    def desktop(self) -> dict:
        result = self._request("/desktop")
        if result.get("wm") is not True or not isinstance(result.get("windows"), list):
            raise PelorusError("Pelorus 无法读取窗口列表，请检查窗口管理器")
        return result

    def tree(self, window_id: int) -> dict:
        result = self._request(f"/window/{_window_id(window_id)}/tree")
        if result.get("id") != window_id or not isinstance(result.get("tree"), dict):
            raise PelorusError("Pelorus 窗口控件树无效")
        return result

    def tools(self) -> list[dict]:
        tools = self._request("/tools").get("tools")
        if not isinstance(tools, list) or any(not isinstance(item, dict) for item in tools):
            raise PelorusError("Pelorus 工具列表无效")
        return tools

    def window(self, window_id: int, verb: str) -> dict:
        if verb not in ("activate", "close", "minimize", "restore", "maximize", "unmaximize"):
            raise PelorusError("Pelorus 窗口操作无效")
        result = self._request(f"/window/{_window_id(window_id)}/{verb}", {})
        if result.get("status") != "ok":
            raise PelorusError("Pelorus 窗口操作未确认", uncertain=True)
        return result

    def focus(self, window_id: int) -> dict:
        return self.window(window_id, "activate")

    def tool(self, name: str, **arguments) -> dict:
        if name not in ("look", "key", "click", "type", "scroll", "drag"):
            raise PelorusError("不支持此 Pelorus 桌面操作")
        result = self._request("/tool", {"name": name, "arguments": arguments})
        if result.get("failed") is not False or not isinstance(result.get("text"), str):
            raise PelorusError(f"Pelorus {name} 操作未确认", uncertain=True)
        return result

    def click(self, x: int, y: int) -> dict:
        return self.tool("click", at=[x, y])

    def key(self, keys: str) -> dict:
        return self.tool("key", keys=keys)

    def type_text(self, text: str, *, replace: bool = False) -> dict:
        return self.tool("type", text=text, replace=replace)
