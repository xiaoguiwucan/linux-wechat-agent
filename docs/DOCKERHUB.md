# DockerHub 发布说明

项目服务镜像用于运行：

- `wechat-memory-sync`
- `wechat-ai-memory`
- `wechat-agent-console`

它不包含：

- 微信登录数据
- 微信数据库
- 解密 key
- 运行记忆库
- 模型 API Key
- Tavily Key

这些私有数据都来自部署机器的 `.env`、`config/`、`runtime/`。

## 登录 DockerHub

```bash
docker login
```

如果镜像名不是默认的 `xiaoguiwucan/linux-wechat-agent`，先确定你的 DockerHub 用户名和仓库名，例如：

```text
docker.io/你的用户名/linux-wechat-agent
```

## 构建并推送

发布前必须先在 `CHANGELOG.md` 添加对应版本的更新日志，例如 `## v0.4.0 - 2026-06-19`。发布脚本会自动检查，缺少更新日志会拒绝推送。

默认版本来自 `VERSION` 文件：

```bash
./scripts/publish-dockerhub.sh docker.io/xiaoguiwucan/linux-wechat-agent
```

指定版本：

```bash
./scripts/publish-dockerhub.sh docker.io/xiaoguiwucan/linux-wechat-agent 0.3.1
```

脚本默认用 buildx 推送多架构 manifest：

```text
linux/amd64
linux/arm64
```

并发布：

```text
docker.io/xiaoguiwucan/linux-wechat-agent:0.3.1
docker.io/xiaoguiwucan/linux-wechat-agent:latest
```

## 多架构发布

发布脚本默认构建 amd64 和 arm64。如需调整平台，可设置 `PLATFORMS`：

```bash
PLATFORMS=linux/amd64,linux/arm64 ./scripts/publish-dockerhub.sh docker.io/xiaoguiwucan/linux-wechat-agent 0.3.1
```

`wechat-selkies` 微信 GUI 镜像 `ghcr.io/nickrunning/wechat-selkies:1.0.6-minimal` 也已验证包含 `linux/amd64` 和 `linux/arm64`。

## 部署机器如何使用已发布的镜像

本版 Compose 默认使用当前源码。仅在已确认所需版本已发布后使用下列预构建配置，避免把旧版 latest 当作新版。

`.env` 中配置：

```env
WECHAT_AGENT_IMAGE=docker.io/xiaoguiwucan/linux-wechat-agent:已发布版本号
WECHAT_AGENT_PULL_POLICY=missing
```

启动：

```bash
docker compose pull
docker compose up -d
```

升级：

```bash
./scripts/backup.sh
docker compose pull
docker compose up -d
```

## DockerHub 页面建议描述

可在 DockerHub 仓库描述中写：

```text
WeChatAgent packages Linux WeChat GUI automation, read-only message sync, long-term memory, AI auto reply, skill management, image understanding, meme sending, web search, and an agent console into a Docker Compose deployment.

Source and deployment guide:
https://github.com/xiaoguiwucan/linux-wechat-agent

Private runtime data is not included in the image. Users must scan-login to WeChat and configure their own LLM/API keys after deployment.
```
