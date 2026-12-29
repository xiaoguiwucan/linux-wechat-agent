# DockerHub 发布说明

v0.7.0 的 Docker Compose 使用两份项目镜像，默认从源码构建。发布预构建版本时请为同一份代码打上匹配的版本标签。

| 镜像 | 构建文件 | 服务 |
| --- | --- | --- |
| `linux-wechat-agent` | 根目录 `Dockerfile` | `wechat-memory-sync`、`wechat-ai-memory`、`wechat-agent-console` |
| `linux-wechat-workspace` | `console-rs/Dockerfile` | `wechat-workspace`，提供 Rust API 和 React 管理页 |

镜像中不包含以下私有资料。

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

将以下示例中的 `<用户名>` 替换为自己有发布权限的 Docker Hub 命名空间。

## 构建并推送

先确认 `VERSION` 和 `CHANGELOG.md` 有一致的版本，如 `0.7.0`。以下命令从仓库根目录执行，会将本地源码构建的镜像推送至指定仓库。

```bash
NAMESPACE='<用户名>'
VERSION="$(tr -d '[:space:]' < VERSION)"
./scripts/publish-dockerhub.sh "docker.io/$NAMESPACE/linux-wechat-agent" "$VERSION"
```

脚本会检查更新日志，默认推送 Python 共用镜像的版本标签与 `latest`，平台为 `linux/amd64,linux/arm64`。它只处理这份镜像。工作台镜像需另外发布。

```bash
docker buildx build --platform linux/amd64,linux/arm64 \
  -f console-rs/Dockerfile \
  -t "docker.io/$NAMESPACE/linux-wechat-workspace:$VERSION" \
  --push .
```

确认两份镜像均包含需要的平台后再更新部署。只构建单个平台时同步调整脚本的 `PLATFORMS` 环境变量和工作台构建命令的 `--platform`。

`wechat-selkies` 微信 GUI 镜像 `ghcr.io/nickrunning/wechat-selkies:1.0.6-minimal` 也已验证包含 `linux/amd64` 和 `linux/arm64`。

## 部署机器如何使用已发布的镜像

以下配置适用于已经发布两份镜像的仓库。将 `<用户名>` 换成受信任的发布者，并按实际发布版本修改标签。

```env
WECHAT_AGENT_IMAGE=docker.io/<用户名>/linux-wechat-agent:0.7.0
WECHAT_AGENT_PULL_POLICY=missing
WECHAT_WORKSPACE_IMAGE=docker.io/<用户名>/linux-wechat-workspace:0.7.0
WECHAT_WORKSPACE_PULL_POLICY=missing
```

已有部署请先按照[升级与回滚](DEPLOY_NAS.md#升级与回滚)停用自动发送并备份。保留当前版本的 Compose 和桌面辅助脚本，再拉取和启动。

```bash
docker compose config --quiet
docker compose pull
docker compose up -d --no-build
docker compose ps
```

## DockerHub 页面建议描述

可在 DockerHub 仓库描述中写：

```text
WeChatAgent packages Linux WeChat GUI automation, read-only message sync, long-term memory, AI auto reply, skill management, image understanding, meme sending, web search, and an agent console into a Docker Compose deployment.

Source and deployment guide:
https://github.com/xiaoguiwucan/linux-wechat-agent

Private runtime data is not included in the image. Users must scan-login to WeChat and configure their own LLM/API keys after deployment.
```
