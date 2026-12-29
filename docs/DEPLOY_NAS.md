# WeChatAgent v0.7.0 的 NAS 部署与升级

本版使用 [wechat-selkies 1.0.6-minimal](https://github.com/nickrunning/wechat-selkies/releases/tag/v1.0.6)。微信桌面支持 AMD64 和 ARM64，保留 `WECHAT_SELKIES_PLATFORM=` 即可让 Docker 按主机架构选择镜像。Compose 从源码构建两份应用镜像。三个 Python 服务共用 `linux-wechat-agent:0.7.0`，Rust 工作台和编译后的 React 页面使用 `linux-wechat-workspace:0.7.0`。部署无需等待 Docker Hub 发布这些版本。

**管理入口统一为 Rust 工作台。** 宿主机 8078 默认映射到 `wechat-workspace:8079`。Python 服务 `wechat-agent-console:8078` 在 Compose 内网承担策略、配置、数据和桌面辅助工作，请勿向宿主机发布它的端口。请将网关指向工作台，更新收藏的[功能入口](WORKSPACE.md#选对入口)。

以下命令使用仓库自带的 Compose 文件。已有部署请先阅读[升级与回滚](#升级与回滚)，尤其是使用自定义网关、证书或离线镜像的 NAS。

## 新安装

准备好 Git、Docker 和 Compose V2。首次构建需要能访问 GHCR、Docker Hub、Debian 软件源、PyPI、npm 和 crates.io。Rust 编译与前端构建在容器内完成。NAS 内存或网络受限时，可先在相同目标架构的机器上构建两份镜像，再离线导入。

```bash
git clone https://github.com/xiaoguiwucan/linux-wechat-agent.git
cd linux-wechat-agent
umask 077
cp .env.example .env
```

编辑 `.env`，给 `PASSWORD` 设置非空的独立强密码。它用于微信桌面和 Pelorus 的 HTTP Basic 认证，与微信密码无关。默认用户名是 `abc`，可通过 `CUSTOM_USER` 修改。按实际文件属主设置 `PUID` 和 `PGID`，可用 `id -u` 与 `id -g` 查看当前用户的数值。两项都应大于零。

**工作台本身不使用上述密码验证用户。** 保持 8078 绑定本机回环。远程使用时通过下方 SSH 隧道，或为整个工作台配置带身份认证的 HTTPS 网关，覆盖 `/`、`/v1/`、`/api/`、`/media/` 和 `/assets/` 等所有路径。

```bash
docker compose config --quiet
docker compose up -d --build
docker compose ps
```

使用 `--quiet` 校验配置可避免将展开后的密码打印到终端。默认只开放本机回环地址。若从另一台电脑使用，可以在那台电脑运行下列命令，把 `user@nas` 换成自己的 SSH 目标，并保持 SSH 连接。

```bash
ssh -N -L 3001:127.0.0.1:3001 -L 8078:127.0.0.1:8078 user@nas
```

| 用途 | 默认入口 | 说明 |
| --- | --- | --- |
| 微信桌面 | [https://localhost:3001/](https://localhost:3001/) | 首次使用请核对证书，输入网页凭据后本人扫码 |
| Rust 工作台 | [http://localhost:8078/](http://localhost:8078/) | 日常消息、接话规则、模型和系统设置 |
| 工作台健康检查 | [http://localhost:8078/v1/health](http://localhost:8078/v1/health) | 确认响应包含 `runtime=rust` 与版本，不会读取聊天内容 |
| 分群接话 | [自动接话](http://localhost:8078/#automation)、[全局接话策略](http://localhost:8078/#talk) | 按群选择模式，核对生效配置和判定理由 |
| 数据与扩展 | [群记忆](http://localhost:8078/#memory)、[照片库](http://localhost:8078/#photos)、[技能管理](http://localhost:8078/#skills) | 其他功能见[入口对照表](WORKSPACE.md#选对入口) |
| 控制器状态 | [http://localhost:8078/api/controller/status](http://localhost:8078/api/controller/status) | 检查桌面后端、连接与可用能力，无需发送消息 |
| AI 记忆 API | NAS 本机 `127.0.0.1:8090` | 保持仅供内部使用 |

控制台用 Compose 网络内的 `http://wechat-selkies:3000` 访问 Pelorus。Compose 会自动同步网页用户名和密码，无需向外单独发布 Pelorus 端口。若使用反向代理，请保留 WebSocket 升级头和发往微信桌面的 Basic 认证头，桌面控制接口与网页需同等保护。浏览器登录成功但日志出现 `disallowed Origin` 时，设置 `SELKIES_ALLOWED_ORIGINS` 为用户实际访问的完整来源，例如 `https://wechat.example.com:3443`，多个来源用英文逗号分隔。

Rust 工作台不挂载 Docker 套接字。Python 内部服务仍需要该套接字管理桌面辅助程序和容器。它通过工作台提供管理能力，因此整个入口都应按 NAS 管理权限保护。工作台将 `./runtime` 只读挂载到 `/runtime`，另将 `./runtime/workspace` 可写挂载到 `/data`。后者用于 SQLite 文件及其 WAL 文件。工作台需要能读取 `/runtime/agent-console/config.json`，不要为了修复权限而将该文件改为公开可读。

## 运行选项

| 变量 | 默认值 | 用途 |
| --- | --- | --- |
| `WECHAT_CONTROL_BACKEND` | `auto` | 选择Python 控制器的后端，可指定 `pelorus` 或 `x11`。Rust 工作台直接使用 Pelorus |
| `SELKIES_PELORUS` | `true` | 启用工作台需要的上游桌面 API |
| `AGENT_CONSOLE_BIND` / `AGENT_CONSOLE_PORT` | `127.0.0.1` / `8078` | 工作台对宿主机的发布地址和端口，容器内监听 8079 |
| `VITE_WECHAT_URL` | 空 | 默认使用当前主机的 HTTPS 3001 端口。可在构建时指定微信桌面的完整 HTTPS 地址，不包含凭据 |
| `MODEL_ALLOWED_ORIGINS` | 空 | Rust 模型连接可额外信任的私有来源，多个来源以英文逗号分隔。只填写协议、主机和非默认端口 |
| `ENABLE_WECHAT_AUTO_LOGIN` | `false` | 微信启动时由 Selkies 尝试点击登录 |
| `AUTO_LOGIN_DELAY` | `3` | 启动后等待 1 至 60 秒再尝试登录 |
| `ENABLE_WECHAT_NIGHTLY_RESTART` | `false` | 上游定时停止与重启微信。停机期间桌面自动化不可用 |
| `WECHAT_NIGHTLY_STOP_TIME` / `WECHAT_NIGHTLY_START_TIME` | `23:30` / `01:30` | 按 `TZ` 时区执行，默认时区为 `Asia/Shanghai` |

改动环境变量后用 `docker compose up -d` 重建受影响的容器。仅执行 `restart` 不会重新加载环境变量。自动登录、延迟、夜间重启和起止时间这五个变量提供首次运行时的默认值，控制台保存的桌面设置优先。

使用自定义来源构建时，`WORKSPACE_NODE_IMAGE`、`WORKSPACE_RUST_IMAGE`、`WORKSPACE_RUNTIME_IMAGE` 分别指定前端、Rust 编译和运行阶段的基础镜像。依赖源可用 `WORKSPACE_NPM_REGISTRY` 与 `WORKSPACE_CARGO_REGISTRY` 调整。只选可信镜像站。修改构建参数或 `VITE_WECHAT_URL` 后执行 `docker compose up -d --build --no-deps wechat-workspace`。

已有可信预构建镜像时，把 `WECHAT_AGENT_IMAGE` 与 `WECHAT_WORKSPACE_IMAGE` 指向对应标签，将两项 `*_PULL_POLICY` 设置为 `missing`。如已离线导入应用和桌面镜像，设置这两项为 `never` 并运行 `docker compose up -d --no-build --pull never`。源码开发可用 `docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build`，该组合使用独立的开发镜像标签。

## 登录与重启设置

工作台的“系统设置”页把登录和重启分为两部分。新安装时三项功能均关闭。已有部署应先检查原来的守护开关。

| 位置 | 触发时机与作用 |
| --- | --- |
| 微信桌面 · Selkies → 启动时自动登录 | 启动微信后等待设定秒数，尝试为已记住的账号点击登录。微信要求扫码或手机确认时仍需本人操作。 |
| 微信桌面 · Selkies → 夜间自动重启微信 | 每天按桌面时区停止和启动微信客户端，NAS 和容器保持运行。可同时启用启动时自动登录。 |
| Agent 登录守护（旧版） | 持续检查消息同步情况，停滞时检查微信窗口。可配置掉线自动点登录、Clawbot 或 Webhook 提醒和恢复通知。 |

**两套机制互斥。** 使用 Selkies 时，先关闭并保存 Agent 登录守护，再开启所需选项并保存桌面设置。切回旧版时，先关闭并保存 Selkies 的两项开关，确认夜间计划已停止，再启用旧版守护。

**停机时间会影响接话。** 默认时区为 `Asia/Shanghai`，停止与启动间隔须为 2 分钟至 12 小时，可跨午夜。启用默认时段会使微信从 23:30 离线到次日 01:30，共两小时。如只需要短时维护，可将停止和启动改为 04:00 和 04:05。微信重新登录后才能恢复桌面操作。

保存时只更新夜间计划，当前微信会话保持不变。自动登录在下次计划启动微信或重新启动桌面容器时采用新设置。已运行的桌面菜单可能仍沿用原来的环境变量。停止前一分钟至计划启动这一分钟内，系统会拒绝更换该计划，以免中断待执行的启动操作。可在设置页或通过 `GET /api/desktop-settings` 核对配置、时区和夜间计划运行状态。

保存后，五项设置写入宿主机的 `./config/.config/wechat-agent/desktop.json`，对应容器内的 `/config/.config/wechat-agent/desktop.json`。容器启动时，`desktop_policy.py launch` 只加载并校验这五项，再交给上游 `/wechat-container-start`。保留 `config/` 即可在容器重建后继续使用已保存的设置。

## 登录后验证

1. 先查看微信桌面和控制器状态，确认窗口识别正常。扫码只建立登录会话。聊天数据源和模型需分别配置及验证。
2. 在控制台核对聊天数据来源、群列表和最新同步时间。全新环境没有历史数据时，索引计数可能是零。
3. 在“模型管理”设置服务地址与模型。Rust 默认只连接可公开解析的 HTTPS 服务。若模型位于 NAS 宿主机，可将 `MODEL_ALLOWED_ORIGINS=http://host.docker.internal:11434` 写进 `.env`，重建工作台后在页面填入 `http://host.docker.internal:11434/v1`。示例端口请按实际服务替换，图片理解需另选视觉模型。
4. 保持所有群规则关闭，停用其他自动发送程序，在获授权的测试群核对完整群名、可见消息和 AI 草稿。按[工作台验证流程](WORKSPACE.md#分步验证)检查接收与判定。工作台只发送群聊纯文本，识别 @ 本人与发出原生蓝色 @ 是两项不同能力。
5. 需要[多群监听](WORKSPACE.md#多群监听)时，让受管群在微信左侧持续可见，逐群选择“仅生成草稿”保存。用另一名成员的新消息测试。工作台按需切群，可能清除未读标记。离线或不可见期间的历史消息不会补发。

## 升级与回滚

从 0.0.12 桌面升级时，Selkies 启动程序可能迁移 `/config/.config/openbox/rc.xml`。请参考[上游迁移说明](https://github.com/nickrunning/wechat-selkies/blob/v1.0.6/README.md)。

1. 在旧部署目录记录源代码版本、镜像标签和摘要、挂载路径、数字 UID/GID。检查上次使用的 `PUID` 和 `PGID`，包括旧版未显式填写的情况。保留旧镜像。
2. 在“自动接话”停止所有群，停用其他发件程序并核对未完成投递，使用旧 Compose 文件运行 `docker compose stop`。在停止状态下做 NAS 快照或完整备份，保留 `config/`、`runtime/`（含 `runtime/workspace/`）、`.env`、Compose 文件、网关配置与证书的数字属主和权限。仓库的 `./scripts/backup.sh` 只打包前三项，其余需另外保存。备份含私人资料，勿提交到 Git 仓库。
3. 使用新版本代码，合并原有的本机设置，保留配置目录和 UID/GID。不要用模板直接覆盖原有 `.env`。旧版模板中固定的镜像名会覆盖新版默认值，请更新以下几项。

   ```dotenv
   WECHAT_SELKIES_IMAGE=ghcr.io/nickrunning/wechat-selkies:1.0.6-minimal
   WECHAT_AGENT_IMAGE=linux-wechat-agent:0.7.0
   WECHAT_AGENT_PULL_POLICY=build
   WECHAT_WORKSPACE_IMAGE=linux-wechat-workspace:0.7.0
   WECHAT_WORKSPACE_PULL_POLICY=build
   WECHAT_CONTROL_BACKEND=auto
   SELKIES_PELORUS=true
   ENABLE_WECHAT_AUTO_LOGIN=false
   ENABLE_WECHAT_NIGHTLY_RESTART=false
   ```

4. 使用飞牛自定义 Compose 或覆盖文件时，合并仓库的 `wechat-workspace` 服务、两项运行目录挂载和全部环境变量。移除 Python 服务原有的 8078 宿主机映射。若网关在同一个 Compose 网络，将管理入口的上游改为 `http://wechat-workspace:8079`。若网关在 NAS 宿主机，仍可使用回环端口 8078。保留桌面原有入口、证书及 WebSocket 代理。
5. 同步仓库的微信容器 `entrypoint`，保留 `./config:/config` 与 `./agent_console:/opt/wechat-controller:ro`。确保目录包含新版 `desktop_policy.py` 和 `wechat_popup.py`。Python 服务的 `WECHAT_DESKTOP_UID=${PUID:-1000}` 随桌面用户设置，供控制台以同一用户运行这两个辅助程序。
6. 确认 `PASSWORD` 非空，原 UID/GID 可读取证书并写入配置目录。源码部署执行 `docker compose config --quiet` 和 `docker compose up -d --build`。Rust 工作台和 Python 内部服务应使用同一版本。更换桌面入口会重建微信容器，请安排维护时间。
7. 按需重新登录，核对 `/v1/health` 含 `runtime=rust` 和版本 `0.7.0`。从“服务状态”“模型管理”“消息归档”和“系统设置”检查桌面、模型、数据和登录策略。原单群规则可继续读取，缺少 `strategy` 的规则按简单规则处理。确认已启用的群数、名单、模式和昵称，先测试草稿再恢复自动发送。
8. 回滚前点击“全部停止”，停掉新版并单独保存新增记录。用停机快照恢复原配置与运行数据，换回原版 Compose、代码、镜像及网关配置。先前版本不能完整读取多群规则。复核投递记录，避免再次发送结果不明的消息。

## 排障

```bash
docker compose ps -a
docker compose logs --tail 60 wechat-selkies wechat-agent-console wechat-workspace
docker compose logs --tail 60 wechat-memory-sync wechat-ai-memory
```

| 现象 | 优先检查 |
| --- | --- |
| 8078 页面无法打开或 `/v1/health` 返回 404 | 检查网关是否指向 `wechat-workspace:8079`，核对服务端口和静态资源缓存 |
| 启用多个群后没有切换 | 确保微信停在可核对的群聊，输入框为空，所有目标群持续可见。查看各群状态，用新的单行文字测试，详见[多群监听](WORKSPACE.md#多群监听) |
| 工作台无法启动 | 检查 `runtime/workspace/` 的写入权限、SQLite 文件及 NAS 剩余空间 |
| 桌面始终不健康 | 查看 `/config` 下配置、证书和 NAS ACL 的权限，核对迁移前后的 UID/GID |
| 控制器认证失败 | 核对 `CUSTOM_USER` 和 `PASSWORD`，重建微信桌面和控制台，让两端同时读取新值 |
| 无法读取桌面设置或独立弹窗 | 检查控制台的 `WECHAT_DESKTOP_UID` 是否与微信容器的 `PUID` 一致，核对控制器只读挂载，检查桌面用户对配置目录的访问权限 |
| 网页可登录但桌面断线 | 检查反向代理 WebSocket 设置与精确来源列表 |
| 模型连接失败 | 容器内的 `127.0.0.1` 指向容器自身，请检查模型服务的实际监听地址 |
| 桌面操作结果不确定 | 先人工核对目标会话和发送记录，避免重复执行 |
