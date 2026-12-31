# WeChatAgent v0.25.0 的 NAS 部署与升级

本地视觉模型为选装服务。使用前请参阅[模型部署与分群功能诊断](VISION.md)，在所需群分别启用采集与分析。

本版使用 [wechat-selkies 1.0.6-minimal](https://github.com/nickrunning/wechat-selkies/releases/tag/v1.0.6)。微信桌面支持 AMD64 和 ARM64，保留 `WECHAT_SELKIES_PLATFORM=` 即可让 Docker 按主机架构选择镜像。Compose 从源码构建两份应用镜像。Rust 镜像 `linux-wechat-workspace:0.25.0` 提供工作台、React 页面、桌面辅助程序和明文记忆索引。独立的历史同步适配器使用 `linux-wechat-agent:0.25.0`。

**管理入口统一为 Rust 工作台。** 宿主机 8078 默认映射到 `wechat-workspace:8079`。人格、技能、接话规则、记忆与配置均由 Rust 处理。升级时停用原 `wechat-agent-console`，保留 `runtime/agent-console/config.json`。请将网关指向工作台，更新收藏的[功能入口](WORKSPACE.md#选对入口)。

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

工作台使用 Docker 套接字控制受管理的桌面和通知服务。即使以只读方式挂载，套接字仍可执行管理操作。请用认证网关保护所有路径，只向可信管理员开放，避免直连公网。运行目录整体只读，配置、归档导入、记忆、通知、报告和工作台数据库使用单独的可写挂载。配置需保持私有，目录需允许工作台用户进行原子替换。升级后保留 SQLite 文件及其 WAL。

## 运行选项

| 变量 | 默认值 | 用途 |
| --- | --- | --- |
| `SELKIES_PELORUS` | `true` | 启用工作台需要的上游桌面 API |
| `AGENT_CONSOLE_BIND` / `AGENT_CONSOLE_PORT` | `127.0.0.1` / `8078` | 工作台对宿主机的发布地址和端口，容器内监听 8079 |
| `VITE_WECHAT_URL` | 空 | 默认使用当前主机的 HTTPS 3001 端口。可在构建时指定微信桌面的完整 HTTPS 地址，不包含凭据 |
| `MODEL_ALLOWED_ORIGINS` | 空 | Rust 模型连接可额外信任的私有来源，多个来源以英文逗号分隔。只填写协议、主机和非默认端口 |
| `ENABLE_WECHAT_AUTO_LOGIN` | `true` | 微信启动时由 Selkies 尝试点击登录 |
| `AUTO_LOGIN_DELAY` | `3` | 启动后等待 1 至 60 秒再尝试登录 |
| `ENABLE_WECHAT_NIGHTLY_RESTART` | `false` | 上游定时停止与重启微信。停机期间桌面自动化不可用 |
| `WECHAT_NIGHTLY_STOP_TIME` / `WECHAT_NIGHTLY_START_TIME` | `23:30` / `01:30` | 按 `TZ` 时区执行，默认时区为 `Asia/Shanghai` |

改动环境变量后用 `docker compose up -d` 重建受影响的容器。仅执行 `restart` 不会重新加载环境变量。自动登录、延迟、夜间重启和起止时间这五个变量提供首次运行时的默认值，控制台保存的桌面设置优先。

使用自定义来源构建时，`WORKSPACE_NODE_IMAGE`、`WORKSPACE_RUST_IMAGE`、`WORKSPACE_RUNTIME_IMAGE` 分别指定前端、Rust 编译和运行阶段的基础镜像。依赖源可用 `WORKSPACE_NPM_REGISTRY` 与 `WORKSPACE_CARGO_REGISTRY` 调整。只选可信镜像站。修改构建参数或 `VITE_WECHAT_URL` 后执行 `docker compose up -d --build --no-deps wechat-workspace`。

已有可信预构建镜像时，把 `WECHAT_AGENT_IMAGE` 与 `WECHAT_WORKSPACE_IMAGE` 指向对应标签，将两项 `*_PULL_POLICY` 设置为 `missing`。如已离线导入应用和桌面镜像，设置这两项为 `never` 并运行 `docker compose up -d --no-build --pull never`。源码开发可用 `docker compose -f docker-compose.yml -f docker-compose.build.yml up -d --build`，该组合使用独立的开发镜像标签。

## 固定微信桌面大小

使用独立群窗时，可以在 `.env` 加入下面一组设置。示例采用适合并排摆放群窗的 3440×1270、96 DPI。其他尺寸请同时修改两处宽和两处高。保留默认的注释状态时，项目沿用上游桌面行为。

```dotenv
SELKIES_ENABLE_RESIZE=false
SELKIES_MANUAL_RESOLUTION=true
SELKIES_MANUAL_WIDTH=3440
SELKIES_MANUAL_HEIGHT=1270
SELKIES_SCALING_DPI=96
DISPLAY_SIZEW=3440
DISPLAY_SIZEH=1270
```

`DISPLAY_SIZEW` 和 `DISPLAY_SIZEH` 是启动尺寸。手动宽高、禁用动态调整和单一 DPI 值共同限制网页连接后的桌面变化。浏览器仍可在本地缩放画面。用户手动拖动、最小化或关闭微信窗口仍会改变实际布局。

在空闲时执行 `docker compose up -d --no-deps wechat-selkies` 让新环境变量生效。重建桌面容器会中断微信连接，可能需要手机确认。连接桌面、调整浏览器大小并重新登录页面后，检查 `docker exec -e DISPLAY=:20 wechat-selkies xdpyinfo` 的尺寸、`/config/.xsettingsd` 中的 `Xft/DPI`（96 对应 98304）和工作台中的独立群窗状态。上述检查适用于使用 X11 的 1.0.6 桌面镜像。

## 多人接话升级检查

更新工作台镜像后也要同步挂载到 `/opt/wechat-controller/wechat-console` 的桌面助手。旧助手无法选择原生引用菜单。确认自动接话中每群的独立来源状态：实时辅助唤醒仅使用桌面通知和 AT-SPI，两者可以各自降级使用；明文历史归档仅用于只读对账与补收核验，需要已配置并成功同步的授权来源，永不触发或唤醒实时回复。只读桌面桥使用桌面镜像已有的 Python D-Bus、GI 和 AT-SPI 组件。无需额外暴露端口。保留旧版工作台数据库、群名单、配置和桌面助手以便回滚。

## 登录与重启设置

推荐开启启动自动登录，关闭夜间自动重启。已有部署先核对「系统设置」实际值。桌面计划和持续检查可以一起启用，分别保存。

| 位置 | 触发时机与作用 |
| --- | --- |
| 微信桌面 · Selkies → 启动时自动登录 | 新安装默认开启。启动微信后等待设定秒数，尝试为已记住的账号点击登录。微信要求扫码或手机确认时仍需本人操作。 |
| 微信桌面 · Selkies → 夜间自动重启微信 | 默认关闭。每天按桌面时区停止和启动微信客户端，NAS 和容器保持运行。 |
| 系统设置 › 掉线守护 | 默认关闭。启用后持续检查微信登录状态，避开上游自动登录等待期和计划停机。可只记录和提醒，或限制尝试次数与冷却时间。同步停滞单独显示。 |

如需外部提醒，先在「通知设置」核对接收地址与凭据。选择「仅站内」并保存会清除之前的外部通知配置。参见[掉线守护、补收与安全重试](RECOVERY.md)。

**停机时间会影响接话。** 默认时区为 `Asia/Shanghai`，停止与启动间隔须为 2 分钟至 12 小时，可跨午夜。启用默认时段会使微信从 23:30 离线到次日 01:30，共两小时。如只需要短时维护，可将停止和启动改为 04:00 和 04:05。微信重新登录后才能恢复桌面操作。

保存时只更新夜间计划，当前微信会话保持不变。自动登录在下次计划启动微信或重新启动桌面容器时采用新设置。已运行的桌面菜单可能仍沿用原来的环境变量。停止前一分钟至计划启动这一分钟内，系统会拒绝更换该计划，以免中断待执行的启动操作。可在设置页或通过 `GET /api/desktop-settings` 核对配置、时区和夜间计划运行状态。

保存后，五项设置写入宿主机的 `./config/.config/wechat-agent/desktop.json`，对应容器内的 `/config/.config/wechat-agent/desktop.json`。容器启动时，`wechat-console desktop-policy launch` 只加载并校验这五项，再交给上游 `/wechat-container-start`。保留 `config/` 即可在容器重建后继续使用已保存的设置。

## 登录后验证

1. 先查看微信桌面和控制器状态，确认窗口识别正常。扫码只建立登录会话。聊天数据源和模型需分别配置及验证。
2. 保持微信主窗口可见、有焦点且没有草稿。打开「群组与成员」，展开目录下方的状态栏，查看微信已有群的最近核验时间和数量。点进群查看「上次同步」。全新环境没有历史数据时，索引计数可能是零，微信桌面的群目录仍可独立读取。
3. 在“模型管理”设置服务地址与模型。Rust 默认只连接可公开解析的 HTTPS 服务。若模型位于 NAS 宿主机，可将 `MODEL_ALLOWED_ORIGINS=http://host.docker.internal:11434` 写进 `.env`，重建工作台后在页面填入 `http://host.docker.internal:11434/v1`。示例端口请按实际服务替换，图片理解需另选视觉模型。
4. 保持所有群规则关闭，停用其他自动发送程序，在获授权的测试群核对完整群名、可见消息和 AI 草稿。按[工作台验证流程](WORKSPACE.md#分步验证)检查接收与判定。工作台只发送群聊纯文本，识别 @ 本人与发出原生蓝色 @ 是两项不同能力。
5. 验证[跨会话监听](WORKSPACE.md#多群监听)时，先给一个测试群保存“仅生成草稿”规则。监听开始后切到另一聊天，请其他成员在测试群发一条新问题，核对草稿，再按需添加更多群。打开会话可能清除未读标记。离线期间的消息不会补发。

## 群目录与名单复查

微信桌面空闲时，工作台通过 `Ctrl+N` 读取「选择一个已有群」中列出的群，成功后每 10 分钟复核。自动发现不会为新群启用接话。目录扫描与成员复查都会操作真实桌面。使用自定义 Compose 时，确认工作台和 Selkies 挂载的 Rust 桌面助手为同一版本。

默认每 30 分钟复查一次人数未变的名单。要改变周期，在 `.env` 设置 `WORKSPACE_ROSTER_REFRESH_SECS=1800`，单位为秒，范围为 `60` 至 `86400`。让 Compose 重新创建 `wechat-workspace` 后，可在群目录状态栏查看生效周期。接话或桌面操作期间复查会顺延，周期越短，切群可能越频繁。

## 升级与回滚

**v0.25.0 迁移**　`wechat-memory-sync` 现在直接运行 `memory/sync_worker.py`；若使用自定义 Compose，请移除旧的 `wait-for-account.py` 启动入口和对应挂载。可选的授权明文 SQLite 来源置于 `runtime/memory/source/`。升级后按群历史同步默认关闭，需在「消息中心 → 历史同步」逐群开启并选择同步来源；历史消息、断线补收和文件导入均为严格只读，永不触发或唤醒实时回复。详见[使用与导入说明](V025.md)。

**v0.24.0 迁移**　已开启跟话题的群沿用原有模式，默认开启动态门槛、兴趣学习和候选句记录。请核对每群的[接话与记录设置](V024.md)。按下方步骤备份并更新应用与桌面助手。核对已有群的[接话习惯](VISION.md#接话习惯)，尤其是自然参与、优先引用和未提交重试。历史补收默认最多核验 3 页，若仅需当前页，设为 1。「功能诊断 › 多群调度」默认开启独立群窗口监听和消息处理追踪。请逐群确认，尤其是保持自动发送的群。追踪只在内存中保留，重启后清空。保留原有守护配置、状态文件和工作台数据库。启用中的群默认会在重连后检查历史，升级前记录各群工作模式，恢复自动发送前逐群核对「功能诊断 › 在线与补收」。参见[升级与验收](RECOVERY.md#升级与验收)。

从 0.0.12 桌面升级时，Selkies 启动程序可能迁移 `/config/.config/openbox/rc.xml`。请参考[上游迁移说明](https://github.com/nickrunning/wechat-selkies/blob/v1.0.6/README.md)。

1. 在旧部署目录记录源代码版本、镜像标签和摘要、挂载路径、数字 UID/GID。检查上次使用的 `PUID` 和 `PGID`，包括旧版未显式填写的情况。保留旧镜像。
2. 在“自动接话”停止所有群，停用其他发件程序并核对未完成投递，使用旧 Compose 文件运行 `docker compose stop`。在停止状态下做 NAS 快照或完整备份，保留 `config/`、`runtime/`（含 `runtime/workspace/`）、`.env`、Compose 文件、网关配置与证书的数字属主和权限。仓库的 `./scripts/backup.sh` 只打包前三项，其余需另外保存。备份含私人资料，勿提交到 Git 仓库。
3. 使用新版本代码，合并原有的本机设置，保留配置目录和 UID/GID。不要用模板直接覆盖原有 `.env`。旧版模板中固定的镜像名会覆盖新版默认值，请更新以下几项。

   ```dotenv
   WECHAT_SELKIES_IMAGE=ghcr.io/nickrunning/wechat-selkies:1.0.6-minimal
   WECHAT_AGENT_IMAGE=linux-wechat-agent:0.25.0
   WECHAT_AGENT_PULL_POLICY=build
   WECHAT_WORKSPACE_IMAGE=linux-wechat-workspace:0.25.0
   WECHAT_WORKSPACE_PULL_POLICY=build
   SELKIES_PELORUS=true
   ENABLE_WECHAT_AUTO_LOGIN=true
   ENABLE_WECHAT_NIGHTLY_RESTART=false
   ```

4. 自定义 Compose 需同步 `wechat-workspace`、`wechat-ai-memory`、`wechat-controller-install`、对应运行目录挂载和环境变量。移除旧 Python 控制台及网关对它的依赖。Compose 内网的管理上游为 `http://wechat-workspace:8079`。保留桌面入口、证书及 WebSocket 代理。
5. 使用仓库的微信桌面入口和目录挂载。一次性安装服务先把 Rust 二进制文件放入 `runtime/controller/`，退出状态 0 表示成功。桌面只读挂载此目录。工作台的 `WECHAT_DESKTOP_UID` 应与桌面用户 UID 一致。
6. 确认 `PASSWORD` 非空，原 UID/GID 可读取证书并写入配置目录。源码部署执行 `docker compose config --quiet` 和 `docker compose up -d --build`。需要单独更新工作台时，先执行 `docker compose run --rm --no-deps wechat-controller-install` 更新同版本桌面工具。更换桌面入口会重建微信容器，请安排维护时间。
7. 按需重新登录，核对 `/v1/health` 含 `runtime=rust` 和版本 `0.25.0`。从“服务状态”“模型管理”“消息归档”和“系统设置”检查桌面、模型、数据和登录策略。原单群规则可继续读取，缺少 `strategy` 的规则按简单规则处理。确认已启用的群数、名单、模式和昵称，先测试草稿再恢复自动发送。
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
| 目录尚未核验或群人数缺失 | 处理草稿、搜索和弹窗，检查微信主窗口焦点及桌面助手版本。核对微信「选择一个已有群」里是否有目标群。可在微信中打开遗漏的群补录。人数要等核验群标题后才显示 |
| 人数没变，名单仍是旧的 | 核对上次同步时间、复查周期及群监听状态。新消息或待处理回复会让复查顺延。同名群需先解决冲突。也可在微信打开目标群，点「同步本群成员」 |
| 启用接话后没有切换 | 核对微信主窗口焦点、草稿、弹窗与搜索状态。目标群需出现可识别的新预览。建议置顶常用群，用新的单行文字测试，详见[多群监听](WORKSPACE.md#多群监听) |
| 工作台无法启动 | 检查 `runtime/workspace/` 的写入权限、SQLite 文件及 NAS 剩余空间 |
| 桌面始终不健康 | 查看 `/config` 下配置、证书和 NAS ACL 的权限，核对迁移前后的 UID/GID |
| 控制器认证失败 | 核对 `CUSTOM_USER` 和 `PASSWORD`，重建微信桌面和控制台，让两端同时读取新值 |
| 无法读取桌面设置或独立弹窗 | 检查控制台的 `WECHAT_DESKTOP_UID` 是否与微信容器的 `PUID` 一致，核对控制器只读挂载，检查桌面用户对配置目录的访问权限 |
| 网页可登录但桌面断线 | 检查反向代理 WebSocket 设置与精确来源列表 |
| 模型连接失败 | 容器内的 `127.0.0.1` 指向容器自身，请检查模型服务的实际监听地址 |
| 桌面操作结果不确定 | 先人工核对目标会话和发送记录，避免重复执行 |
