# Local WeChat Memory Suite

This workspace runs browser-based WeChat plus a read-only local memory pipeline.

## Services

- `wechat-selkies`: browser WeChat, exposed on `https://localhost:3001`.
- `wechat-memory-sync`: read-only decrypt/sync worker, writes `runtime/memory/wechat_memory.sqlite`.
- `wechat-ai-memory`: AI memory API and incremental indexer, exposed on `http://127.0.0.1:8090`.
- `wechat-controller-install` installs the Rust desktop helper before Selkies starts.
- `wechat-workspace` serves the Rust API and React dashboard at `http://127.0.0.1:8078`. This port maps to container port 8079. Use an authenticated gateway or SSH tunnel for remote access.

Compose builds `linux-wechat-agent:0.14.0` for the separate history sync adapter and `linux-wechat-workspace:0.14.0` for the Rust management API, memory indexer, desktop helper and React dashboard. Set a nonempty `PASSWORD` in `.env` for the desktop. The dashboard has no built-in login. Read the [deployment guide](docs/DEPLOY_NAS.md) before upgrading. See the [workspace guide](docs/WORKSPACE.md) for per-group rules and visible-session limits.

## Group discovery and replies

Keep the WeChat main window visible and focused. When idle, the workspace uses `Ctrl+N` to read the existing groups listed by the desktop client. It checks the directory again after 10 minutes. A newly discovered group has no automatic reply rule. The directory can also contain saved groups and archived records.

The workspace rechecks member lists even when the headcount stays the same. Set `WORKSPACE_ROSTER_REFRESH_SECS` in `.env` to change the default of 1800 seconds. The supported range is 60 to 86400 seconds. Replies take priority, so busy groups can take longer to refresh.

One or more enabled groups can be monitored from another verified chat. On supported tabs, the workspace may automatically return to Chats. Opening a chat for a roster check or a draft can clear its unread badge. A draft in the WeChat input, an open dialog or a search pauses navigation. Hidden or incomplete previews can cause missed messages. The workspace skips ambiguous group names and does not replay offline history.

## Data Boundaries

- Original WeChat data is mounted read-only into our memory services via `./config:/app/config:ro`.
- Generated decrypt copies and memory stores live under `runtime/`.
- AI memory data lives under `runtime/ai-memory/`.
- The AI memory service does not send messages, control WeChat, or write WeChat metadata.

## Deploy

```bash
docker compose config --quiet
docker compose up -d --build
```

Rebuild after code changes:

```bash
./scripts/dev-up.sh
```

## Useful Checks

```bash
docker compose ps
curl -sS http://127.0.0.1:8078/v1/health | jq
curl -sS http://127.0.0.1:8090/api/status | jq
curl -sS http://127.0.0.1:8078/api/suite-status | jq
```

## AI Memory API

Search long-term memory:

```bash
curl -sS 'http://127.0.0.1:8090/api/search?q=微信&limit=5' | jq
```

Build context for a future bot:

```bash
curl -sS 'http://127.0.0.1:8090/api/context?chat=18725461928%40chatroom&q=微信&recent_limit=20&memory_limit=8' | jq
```

CLI helper:

```bash
python ai/cli.py status
python ai/cli.py chats
python ai/cli.py search 微信 --limit 5
```
