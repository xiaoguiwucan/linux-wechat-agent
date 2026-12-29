# WeChatAgent v0.5.0 的 NAS 部署与升级

本版使用 [wechat-selkies 1.0.6-minimal](https://github.com/nickrunning/wechat-selkies/releases/tag/v1.0.6)。微信桌面支持 AMD64 和 ARM64，保留 `WECHAT_SELKIES_PLATFORM=` 即可让 Docker 按主机架构选择镜像。三个 Python 服务共用一份从当前源码构建的 `linux-wechat-agent:0.5.0` 镜像。部署不依赖 Docker Hub 上的同名版本。

以下命令使用仓库自带的 Compose 文件。已有部署请先阅读[升级与回滚](#升级与回滚)，尤其是使用自定义网关、证书或离线镜像的 NAS。

## 新安装

准备好 Git、Docker 和 Compose V2。首次构建需要能访问 GHCR、Docker Hub、Debian 软件源和 PyPI，建议至少准备 4 GB 内存。

```bash
git clone https://github.com/xiaoguiwucan/linux-wechat-agent.git
cd linux-wechat-agent
umask 077
cp .env.example .env
```

编辑 `.env`，给 `PASSWORD` 设置非空的独立强密码。它用于网页和 Pelorus 的 HTTP Basic 认证，与微信密码无关。默认用户名是 `abc`，可通过 `CUSTOM_USER` 修改。按实际文件属主设置 `PUID` 和 `PGID`，可用 `id -u` 与 `id -g` 查看当前用户的数值。两项都应大于零。

```bash
docker compose config --quiet
docker compose up -d
docker compose ps
```

使用 `--quiet` 校验配置可避免将展开后的密码打印到终端。默认只开放本机回环地址。若从另一台电脑使用，可以在那台电脑运行下列命令，把 `user@nas` 换成自己的 SSH 目标，并保持 SSH 连接。

```bash
ssh -N -L 3001:127.0.0.1:3001 -L 8078:127.0.0.1:8078 user@nas
```

| 用途 | 默认入口 | 说明 |
| --- | --- | --- |
| 微信桌面 | [https://localhost:3001/](https://localhost:3001/) | 首次使用请核对证书，输入网页凭据后本人扫码 |
| 管理控制台 | [http://localhost:8078/](http://localhost:8078/) | 可管理容器，保持本机访问或使用带认证的 HTTPS 网关 |
| 控制器状态 | [http://localhost:8078/api/controller/status](http://localhost:8078/api/controller/status) | 检查后端、连接与可用能力，无需发送消息 |
| AI 记忆 API | NAS 本机 `127.0.0.1:8090` | 保持仅供内部使用 |

控制台用 Compose 网络内的 `http://wechat-selkies:3000` 访问 Pelorus。Compose 会自动同步网页用户名和密码，无需向外单独发布 Pelorus 端口。若使用反向代理，请保留 WebSocket 升级头和发往微信桌面的 Basic 认证头，桌面控制接口与网页需同等保护。浏览器登录成功但日志出现 `disallowed Origin` 时，设置 `SELKIES_ALLOWED_ORIGINS` 为用户实际访问的完整来源，例如 `https://wechat.example.com:3443`，多个来源用英文逗号分隔。

本版微信桌面使用 Docker 默认进程隔离，不再挂载密钥提取工具。AI 记忆服务不再挂载 Docker 套接字。控制台仍保留该套接字以支持管理功能，请将控制台当作 NAS 管理入口保护。

## 运行选项

| 变量 | 默认值 | 用途 |
| --- | --- | --- |
| `WECHAT_CONTROL_BACKEND` | `auto` | 优先使用 Pelorus。可指定 `pelorus` 或 `x11`，后者需要兼容的 X11 环境和工具 |
| `SELKIES_PELORUS` | `true` | 启用上游桌面 API |
| `ENABLE_WECHAT_AUTO_LOGIN` | `false` | 微信启动时由 Selkies 尝试点击登录 |
| `AUTO_LOGIN_DELAY` | `3` | 启动后等待 1 至 60 秒再尝试登录 |
| `ENABLE_WECHAT_NIGHTLY_RESTART` | `false` | 上游定时停止与重启微信。停机期间桌面自动化不可用 |
| `WECHAT_NIGHTLY_STOP_TIME` / `WECHAT_NIGHTLY_START_TIME` | `23:30` / `01:30` | 按 `TZ` 时区执行，默认时区为 `Asia/Shanghai` |

改动环境变量后用 `docker compose up -d` 重建受影响的容器。仅执行 `restart` 不会重新加载环境变量。表中最后五项是首次运行的默认值，控制台保存的桌面设置优先。

已有可信预构建镜像时，将 `WECHAT_AGENT_IMAGE` 指向实际存在的完整标签，并设置 `WECHAT_AGENT_PULL_POLICY=missing`。如已离线导入应用和桌面镜像，可用 `docker compose up -d --no-build --pull never`。源码开发仍可用 `docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build`，该组合使用独立的开发镜像标签。

## 登录与重启设置

控制台的“设置”页把登录和重启分为两部分。新安装时三项功能均关闭。已有部署应先检查原来的守护开关。

| 位置 | 触发时机与作用 |
| --- | --- |
| 微信桌面 · Selkies → 启动时自动登录 | 启动微信后等待设定秒数，尝试为已记住的账号点击登录。微信要求扫码或手机确认时仍需本人操作。 |
| 微信桌面 · Selkies → 夜间自动重启微信 | 每天按桌面时区停止和启动微信客户端，NAS 和容器保持运行。可同时启用启动时自动登录。 |
| Agent 登录守护（旧版） | 持续检查消息同步情况，停滞时检查微信窗口。可配置掉线自动点登录、Clawbot 或 Webhook 提醒和恢复通知。 |

**两套机制互斥。** 使用 Selkies 时，先取消“启用登录守护”并点击“保存守护”，再开启所需选项并点击“保存桌面设置”。切回旧版时，先关闭并保存 Selkies 的两项开关，确认夜间计划已停止，再启用旧版守护。

**停机时间会影响接话。** 默认时区为 `Asia/Shanghai`，停止与启动间隔须为 2 分钟至 12 小时，可跨午夜。启用默认时段会使微信从 23:30 离线到次日 01:30，共两小时。如只需要短时维护，可将停止和启动改为 04:00 和 04:05。微信重新登录后才能恢复桌面操作。

保存时只更新夜间计划，当前微信会话保持不变。自动登录在下次计划启动微信或重新启动桌面容器时采用新设置。已运行的桌面菜单可能仍沿用原来的环境变量。停止前一分钟至计划启动这一分钟内，系统会拒绝更换该计划，以免中断待执行的启动操作。可在设置页或通过 `GET /api/desktop-settings` 核对配置、时区和夜间计划运行状态。

保存后，五项设置写入宿主机的 `./config/.config/wechat-agent/desktop.json`，对应容器内的 `/config/.config/wechat-agent/desktop.json`。容器启动时，`desktop_policy.py launch` 只加载并校验这五项，再交给上游 `/wechat-container-start`。保留 `config/` 即可在容器重建后继续使用已保存的设置。

## 登录后验证

1. 先查看微信桌面和控制器状态，确认窗口识别正常。扫码只建立登录会话。聊天数据源和模型需分别配置及验证。
2. 在控制台核对聊天数据来源、群列表和最新同步时间。全新环境没有历史数据时，索引计数可能是零。
3. 在“模型”页面设置服务地址与模型。NAS 宿主机模型可使用 `http://host.docker.internal:端口/v1`，其他机器请填实际可达的模型地址。图片理解技能需单独选择视觉模型。
4. 保持自动回复关闭，在获授权的测试群中检查切群、完整群名搜索、输入框和蓝色 @ 草稿。核对选中的成员和正文后在微信中清除测试草稿，全程无需发送。参见 [Pelorus 控制与验证](PELORUS.md)。

## 升级与回滚

从 0.0.12 桌面升级时，Selkies 启动程序可能迁移 `/config/.config/openbox/rc.xml`。请参考[上游迁移说明](https://github.com/nickrunning/wechat-selkies/blob/v1.0.6/README.md)。

1. 在旧部署目录记录源代码版本、镜像标签和摘要、挂载路径、数字 UID/GID。检查上次使用的 `PUID` 和 `PGID`，包括旧版未显式填写的情况。保留旧镜像。
2. 暂停自动回复，使用旧 Compose 文件运行 `docker compose stop`。在停止状态下做 NAS 快照或完整备份，保留 `config/`、`runtime/`、`.env`、Compose 文件、网关配置与证书的数字属主和权限。仓库的 `./scripts/backup.sh` 只打包前三项，其余需另外保存。备份含私人资料，勿提交到 Git 仓库。
3. 使用新版本代码，合并原有的本机设置，保留配置目录和 UID/GID。不要用模板直接覆盖原有 `.env`。旧版模板中固定的镜像名会覆盖新版默认值，请更新以下几项。

   ```dotenv
   WECHAT_SELKIES_IMAGE=ghcr.io/nickrunning/wechat-selkies:1.0.6-minimal
   WECHAT_AGENT_IMAGE=linux-wechat-agent:0.5.0
   WECHAT_AGENT_PULL_POLICY=build
   WECHAT_CONTROL_BACKEND=auto
   SELKIES_PELORUS=true
   ENABLE_WECHAT_AUTO_LOGIN=false
   ENABLE_WECHAT_NIGHTLY_RESTART=false
   ```

4. 使用飞牛自定义 Compose 或覆盖文件时，同步仓库的微信容器 `entrypoint`，保留 `./config:/config` 与 `./agent_console:/opt/wechat-controller:ro`。确保目录包含新版 `desktop_policy.py` 和 `wechat_popup.py`。控制台的 `WECHAT_DESKTOP_UID=${PUID:-1000}` 随桌面用户设置，供控制台以同一用户运行这两个辅助程序。
5. 确认 `PASSWORD` 非空，原 UID/GID 可读取证书并写入配置目录。源码部署执行 `docker compose config --quiet` 和 `docker compose up -d --build`，以更新启动入口并重建应用镜像。更换入口会重建微信容器，请安排维护时间。核验桌面、控制器状态、账号与历史记录。如需重新登录，请本人确认。
6. 按[登录与重启设置](#登录与重启设置)核对旧版守护和已保存的桌面策略，再决定是否恢复自动回复。
7. 如需回滚，先停止新版，单独保留新版运行数据，再从停机快照还原旧配置和数据，使用原始版本的代码、Compose 文件和镜像重建。不要用旧容器直接打开已迁移的配置目录。

## 排障

```bash
docker compose ps -a
docker compose logs --tail 60 wechat-selkies wechat-agent-console
docker compose logs --tail 60 wechat-memory-sync wechat-ai-memory
```

| 现象 | 优先检查 |
| --- | --- |
| 桌面始终不健康 | 查看 `/config` 下配置、证书和 NAS ACL 的权限，核对迁移前后的 UID/GID |
| 控制器认证失败 | 核对 `CUSTOM_USER` 和 `PASSWORD`，重建微信桌面和控制台，让两端同时读取新值 |
| 无法读取桌面设置或独立弹窗 | 检查控制台的 `WECHAT_DESKTOP_UID` 是否与微信容器的 `PUID` 一致，核对控制器只读挂载，检查桌面用户对配置目录的访问权限 |
| 网页可登录但桌面断线 | 检查反向代理 WebSocket 设置与精确来源列表 |
| 模型连接失败 | 容器内的 `127.0.0.1` 指向容器自身，请检查模型服务的实际监听地址 |
| 桌面操作结果不确定 | 先人工核对目标会话和发送记录，避免重复执行 |
