# Changelog

## v0.6.0 - 2026-12-29

### Rust 管理工作台

- 新增 Rust、Axum 和 React 工作台。浏览器沿用 8078 入口，内部转至 `wechat-workspace:8079`。原 Python 服务继续处理经典功能、部分设置写入和桌面辅助操作，保留 `/classic` 入口。
- 消息中心读取 Pelorus 可见会话和消息，支持精确打开群聊、复制、保存当前快照、引用消息起草回复和二次确认发送群文本。复核窗口、会话、最近消息和输入框，投递结果不明确时保留记录并停止重试。
- 模型管理沿用现有配置。手动起草和简单规则由 Rust 直接请求兼容 OpenAI 的聊天模型，变更地址需重新提供密钥。私有模型服务通过 `MODEL_ALLOWED_ORIGINS` 指定可信来源。

### 单群自动接话

- 可为当前群绑定登录账号的昵称。优先回应明确 @ 本人的文字，排除其他成员和全体提及。换群时清空旧绑定。普通规则保留原有评分与频率设置。

- 新安装默认关闭自动接话，预选“人格与评分”（`persona`）。旧规则缺少 `strategy` 时继续按“简单规则”（`simple`）执行，触发词和冷却时间只对简单规则生效。工作台单群监听与经典多群自动发送互斥。
- 人格策略沿用 Agent 启用状态、维护暂停、允许群、成员排除、人格、别名、评分和发送延时。默认轮询间隔为 5 秒，正常模式默认门槛为 38 分。“上次判定”展示分数、门槛和回复或跳过的原因。
- 启用非零频率限制后，按本群工作台已确认的自动投递计算最小间隔和过去一小时的次数。收到一条没有回复的消息后，连续回复计数重置。
- Rust 读取 Pelorus 可见消息，负责去重、保存草稿、写入、提交和核对桌面回显。内部 Python 接口 `POST /internal/workspace/plan` 读取策略、判分、调用模型和改写风格，不操作微信。
- 修复未读条数标记导致群成员识别失败的问题。末条单行正文先于会话预览刷新时，若可见消息保持不变，最多再核对两轮。工作台只发送纯文本，原生蓝色 @ 和图片操作仍由经典控制器提供。

### 归档、扩展与运维

- 新工作台将规则、收发记录、自动草稿、会话快照和投递状态存入 `runtime/workspace/`。可将已发送正文和自动草稿恢复到原群编辑区，再次发送需重新确认。原消息和 AI 记忆库保持独立，支持只读检索及按页导出。
- 扩展中心显示技能权限和最近运行结果。修复刷新内置技能列表会重置停用状态的问题，减少重复写入，隐藏技能配置中的常见凭据。
- 系统设置沿用上游自动登录、夜间重启和旧版登录守护。升级需同时更新两个应用镜像、工作台挂载和反向代理目标。

详见[工作台指南](docs/WORKSPACE.md)和[NAS 升级与回滚](docs/DEPLOY_NAS.md#升级与回滚)。

## v0.5.0 - 2026-12-29

### 微信桌面与自动化

- 适配 [wechat-selkies 1.0.6-minimal](https://github.com/nickrunning/wechat-selkies/releases/tag/v1.0.6)。Pelorus 通过桌面窗口和辅助功能树定位会话、搜索框与输入框。精确匹配可见会话后直接打开，其他情况使用全名搜索。
- 加入自动选择、Pelorus 和 X11 三种模式。控制台的服务状态页可只读检测窗口、登录状态和控件可见性。X11 自动发现显示器，保留图片剪贴板支持。
- 遇到同名群、标题冲突、已有草稿、焦点丢失、正文回读不符或提交结果不明时停止操作。手动与定时自动回复互斥，重启后不会自动重放处于提交阶段的任务。
- 修复 Docker Engine 分段返回执行结果时控制器读不到输出，以及全新空库首次查看会话列表失败的问题。

### 性能与部署

- 状态统计按库分组查询。停用自动回复时减少重复写盘，后台标签页暂停轮询，恢复时刷新。保留群策略、成员排除、记忆、技能、人格与日报入口。
- Compose 默认从源码构建共享应用镜像，要求非空网页密码。基础部署移除额外进程跟踪权限、宽松 seccomp 配置及 AI 服务的 Docker 套接字。升级前请备份配置和数据，更新已有 .env 的镜像版本并保留 UID/GID。
- 实测范围覆盖 x86_64 上的登录窗口、独立测试窗口、图片剪贴板及控制台。登录后的聊天路径使用模拟数据验证，没有向真实会话发消息。

详见 [Pelorus 控制器与验证范围](docs/PELORUS.md) 和 [NAS 升级说明](docs/DEPLOY_NAS.md)。

## v0.4.2 - 2026-06-20

### Added
- Added a dedicated system log console with category, level, keyword search, live refresh, and detailed failure records.
- Added Top10 style-persona distillation for each group, including persona cards, evidence retrieval, manual persona switching, and optional LLM style rewriting.
- Added per-group auto-reply strategy settings for mode, threshold, meme probability, and switch/send delay overrides.
- Added a global style-rewrite toggle so auto replies can skip the extra rewrite model call when speed matters.

### Changed
- Auto-reply allowed chats now include enabled per-group settings, so a group with its own strategy is no longer silently ignored if the old whitelist is incomplete.
- WeChat group switching uses short search keywords with a two-character fallback for other groups.
- Text and image sending now force target-chat verification instead of trusting stale cached active chat state, reducing wrong-group sends.
- Auto-reply no longer sends local fallback text when the LLM or memory evidence fails; failures are recorded in the log console instead.
- The v0.4.1 per-group excluded-member UI and backend guard are preserved alongside the new persona/logging features.

### Fixed
- Fixed a wrong-group send risk where replies could reuse a previous active chat after switching between groups.
- Fixed message scanning so multiple configured groups can be considered instead of only one active group.
- Fixed daily report live-status code that referenced an unset variable before image sending.
- Fixed WeChat memory sync instability caused by FTS auxiliary databases and added a REINDEX/integrity retry path for malformed SQLite reads.
- Fixed release branch reconciliation so v0.4.2 keeps v0.4.1 documentation, changelog, and release checks.

## v0.4.1 - 2026-06-19

### Added
- Added per-group auto-reply member exclusion lists.
- Added searchable group-member picker for exclusion settings.
- Added a visible excluded-member list with removable member chips in the auto-reply console.

### Changed
- Auto-reply scoring, candidate scanning, and final execution now all honor excluded members.
- Excluded member matching now checks member username, alias, group nickname, remark, nickname, and synced contact metadata.
- The auto-reply settings form no longer refreshes over the user while they are editing exclusion settings.

### Fixed
- Fixed the exclusion panel showing “waiting for group list” when chats loaded after the auto-reply form rendered.
- Fixed clearing all excluded members so old chat keys do not survive config deep-merge saves.
- Fixed filtered member selection so searching does not accidentally remove already excluded members hidden by the current search.

## v0.4.0 - 2026-06-19

### Added
- Added Clawbot-based WeChat login guard notifications with repeat reminders and manual check controls.
- Added visual WeChat UI state detection for `login_required`, `login_pending`, and active chat states.
- Added richer memory database management, grouped export/import entry points, and image memory gallery workflows.
- Added image understanding skill configuration, model connectivity checks, and image upload testing support.
- Added evidence-driven person profile rebuilding with progress state, profile tags, and relationship data improvements.

### Changed
- Improved overview universe layout, leaderboard responsiveness, rank styling, and high-density screen behavior.
- Improved auto-reply routing, mention handling, self-message filtering, meme trigger behavior, and real-time reply status.
- Improved summary/report generation templates, nickname mapping, and memory-backed chat summary behavior.
- Improved skill management and built-in skill behavior for search, memes, article cards, and image-only replies.

### Fixed
- Fixed WeChat login recovery false positives where fresh sync status could incorrectly send “restored online”.
- Fixed login guard auto-click coordinates for “我知道了” and “登录”, then waits for mobile confirmation instead of claiming recovery.
- Fixed several settings persistence issues where saved mode, limit, and skill parameters could revert after refresh.
- Fixed multiple UI clipping/overlap problems in leaderboards, profile cards, image gallery, and overview controls.

## v0.3.1 - 2026-06-18

### Changed
- Published the project service image as a multi-architecture DockerHub manifest for `linux/amd64` and `linux/arm64`.
- Removed the default `linux/arm64` platform pin from the WeChat GUI service so x86 hosts can automatically pull `linux/amd64`.
- Updated deployment docs to describe x86 NAS, Intel/AMD servers, ARM NAS, and Apple Silicon compatibility.
- Updated DockerHub publishing script to use `docker buildx build --platform linux/amd64,linux/arm64 --push` by default.

### Verified
- Verified `ghcr.io/nickrunning/wechat-selkies:0.0.12-minimal` includes both `linux/amd64` and `linux/arm64` manifests.

## v0.3.0 - 2026-06-18

### Added
- Added production-oriented Docker Compose release packaging.
- Added `.env.example` for safe deployment configuration without leaking local runtime data.
- Added DockerHub image workflow and local development compose override.
- Added NAS/new-computer deployment guide, feature overview, DockerHub publishing guide, and GitHub release checklist.
- Added scripts for account directory detection, key extraction, runtime backup, restore, local development startup, and DockerHub publishing.

### Changed
- Replaced hardcoded local WeChat account paths with env-driven `WECHAT_ACCOUNT_DIR_NAME`.
- Updated agent console refresh logic to use configured or auto-discovered WeChat DB paths.
- Kept release deployments image-based while preserving a build override for local development.
- Added `host.docker.internal` mapping for model services running on the host.

### Security
- Confirmed `.env`, `config/`, `runtime/`, backups, WeChat keys, and private database files stay out of Git and Docker images.

## v0.2.0 - 2026-06-15

### Added
- Added automatic free-talk reply worker for group messages.
- Added threshold-based auto send mode using the existing talk scoring rules.
- Added per-chat watermarks so enabling auto reply does not reply to old history.
- Added automatic outbox metadata for score, threshold, decision, trigger, and send confirmation.
- Added auto reply status API and console controls for auto-send mode, allowed groups, poll interval, and random delays.

### Changed
- Auto replies reuse the verified WeChat UI sender: switch to target group, paste, validate input, then send.
- WeChat UI operations stay serialized while scoring and message scanning can cover multiple groups.
- Consecutive replies to the same group reuse the current WeChat chat instead of searching again, with forced reopen fallback on verification mismatch.

## v0.1.0 - 2026-06-15

### Added
- Added manual WeChat reply delivery from the agent console.
- Added automatic group switching and short search keywords for preset target groups.
- Added random delay support for group switching and send actions.
- Added reply outbox records for draft/send attempts.

### Fixed
- Fixed stale preview state causing replies to use the previous selected group.
- Fixed full group-name search opening WeChat global search instead of the local chat.
- Fixed small WeChat window detection after container restart.
- Fixed clipboard paste reliability under Selkies clipboard monitoring.
- Fixed false success by verifying pasted text through direct input-box copy-back.

### Notes
- Runtime data, decrypted databases, local config, certificates, and secrets are intentionally excluded from Git.
- Actual WeChat UI operations remain serialized to prevent two sends from fighting over the same input box.
