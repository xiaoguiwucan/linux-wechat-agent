<div align="center">

# WeChatAgent

### Linux 微信消息、记忆与自动接话工作台

<p>
  <strong>在 NAS 上查看当前会话、起草回复、核对发送结果，按群使用长期记忆与技能。</strong>
</p>

<p>
  <a href="https://github.com/xiaoguiwucan/linux-wechat-agent">
    <img alt="GitHub" src="https://img.shields.io/badge/GitHub-linux--wechat--agent-181717?style=for-the-badge&logo=github">
  </a>
  <a href="https://hub.docker.com/r/xiaoguiwucan/linux-wechat-agent">
    <img alt="DockerHub" src="https://img.shields.io/badge/DockerHub-xiaoguiwucan%2Flinux--wechat--agent-2496ED?style=for-the-badge&logo=docker&logoColor=white">
  </a>
  <img alt="Version" src="https://img.shields.io/badge/Version-v0.6.0-00A86B?style=for-the-badge">
  <img alt="Platforms" src="https://img.shields.io/badge/Platforms-amd64%20%7C%20arm64-6C5CE7?style=for-the-badge">
</p>

<p>
  <code>微信窗口 HTTPS 3001</code>
  ·
  <code>控制台 8078</code>
  ·
  <code>AI 记忆 8090</code>
  ·
  <code>Docker Compose 一套部署</code>
</p>

</div>

WeChatAgent v0.6.0 在原来的 8078 端口提供 Rust 和 React 管理工作台。登录微信后可从“消息中心”查看当前窗口，用已配置的模型起草回复，核对目标群后发送。新安装默认关闭自动接话，预选“人格与评分”。经典的多群策略、记忆、技能和图片功能可从“扩展中心”或 `/classic` 打开。

[工作台使用指南](docs/WORKSPACE.md) · [NAS 部署与回滚](docs/DEPLOY_NAS.md) · [更新日志](CHANGELOG.md)

> 默认不会把模型密钥、微信数据库、登录数据、运行记忆上传到 GitHub 或镜像。新机器部署后需要自己登录微信并配置模型。

## 功能总览

| 模块 | 能力 |
| --- | --- |
| 工作概览 | 查看桌面连接、当前会话、模型、接话规则、今日收发数量和最近投递 |
| 消息中心 | 读取可见消息、精确切换会话、保存快照、引用消息交给模型起草、确认群文本发送 |
| 工作台接话 | 监听当前打开的一个群，按人格、别名和评分判断是否接话，显示判定原因。也可使用简单规则设置触发词和冷却时间 |
| 记录与日志 | 分开查看工作台记录、历史消息、事实和会话，恢复草稿，核对投递状态，筛选并导出本页 JSON |
| 浏览器微信 | 通过 `wechat-selkies` 在浏览器里操作 Linux 微信，HTTPS 端口 `3001`，HTTP 端口 `3000` |
| 桌面设置 | 启动时自动登录、夜间定时停止与启动微信，也可选择旧版 Agent 登录守护 |
| 聊天同步 | 只读解密微信数据库，增量同步消息、成员、媒体和会话状态 |
| 长期记忆 | 消息索引、事实库、人物画像、群摘要、知识图谱、关系视图 |
| 经典自动回复 | 评分阈值判断、@ 必回、群组自动切换、随机延迟、避免回复自己 |
| 技能系统 | 支持 `SKILL.md`、内置技能、OpenAPI/HTTP 技能、导入导出、权限开关、运行日志 |
| 内置技能 | 网络搜索、斗图发图、公众号标题识别、图片理解 |
| 群日报 | 基于真实聊天记录生成图文日报，可作为图片发送到群 |
| 图片记忆库 | 群图解析、标签入库、画廊展示、失败重试、按群导入导出 |
| 控制台 | 服务状态、模型配置、模式参数、回复实时状态，经典控制台保留宇宙总览、排行榜 |
| 数据维护 | 按群导出/导入、全量备份、运行数据恢复 |

## 版本更新

> 每一个发布版本都必须写入 `CHANGELOG.md`。发布脚本会自动检查更新日志，缺少对应版本记录会拒绝发布镜像。

<table>
  <tr>
    <td width="20%" align="center">
      <h3>v0.6.0</h3><strong>Rust 工作台</strong><br>
      <sub>2026-12-29</sub><br>
    </td>
    <td>
      <ul>
        <li>工作概览、消息中心、消息归档、接话规则、模型、扩展和系统管理使用统一导航。</li>
        <li>Rust 服务通过 Pelorus 核对可见会话。消息发送前重新检查群聊与草稿，结果不明时停止重发。</li>
        <li>单群接话可沿用人格、评分、名单、频率限制与发送延时，支持仅生成草稿。旧规则保留原有触发方式。</li>
        <li>经典控制台保留原有功能。升级时需要同步更新 Rust 和 Python 镜像及网关目标。</li>
      </ul>
      <a href="docs/WORKSPACE.md">查看使用方法和限制</a> · <a href="docs/DEPLOY_NAS.md#升级与回滚">升级与回滚</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.5.0</h3><strong>Pelorus 桌面控制</strong><br>
      <sub>2026-12-29</sub><br>
    </td>
    <td>
      <ul>
        <li>适配 wechat-selkies 1.0.6。优先从控件树精确选择会话，支持按完整名称搜索。</li>
        <li>核对选中会话、群标题和以群名命名的输入框。蓝色 @ 先匹配成员，再回读提及对象和正文。</li>
        <li>新增“设置”页，管理 Selkies 自动登录、夜间重启与旧版 Agent 登录守护。</li>
        <li>新增控制器检测，减少数据库连接、闲置写盘和后台页面请求。</li>
      </ul>
      <a href="docs/PELORUS.md">查看控制方式、性能测试与限制</a> · <a href="docs/DEPLOY_NAS.md">升级及回滚</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.4.2</h3>
      <strong>接话稳定与人格蒸馏</strong><br>
      <sub>2026-06-20</sub><br><br>
      <img alt="v0.4.2" src="https://img.shields.io/badge/previous-808080?style=flat-square">
    </td>
    <td>
      <strong>新增</strong>
      <ul>
        <li>新增独立“系统日志”菜单，支持分类、等级、关键词筛选和实时刷新，失败原因会按秒记录。</li>
        <li>新增当前群 Top10 人格蒸馏库：人格卡、证据原话、手动切换、测试改写和 12 小时刷新入口。</li>
        <li>新增单群独立接话策略：每个群可单独配置模式、阈值、斗图概率、切群延迟和发送延迟。</li>
        <li>新增性格改写总开关，想要更快回复时可以关闭额外 LLM 改写链路。</li>
      </ul>
      <strong>优化</strong>
      <ul>
        <li>启用单群策略的群会自动进入自动回复扫描范围，不再依赖旧白名单是否完整。</li>
        <li>微信切群支持短关键词，未指定时默认使用群名前两个字搜索。</li>
        <li>文本和图片发送都会重新打开并验证目标群，降低复用旧聊天窗口导致发错群的风险。</li>
        <li>保留 v0.4.1 的按群排除接话成员功能，并接入新自动回复链路。</li>
      </ul>
      <strong>修复</strong>
      <ul>
        <li>修复多群自动回复只处理一个群、其他群无反应的问题。</li>
        <li>修复从测试群切到其他群时可能把回复发到上一个群的风险。</li>
        <li>修复群日报图片发送状态里引用未定义变量的问题。</li>
        <li>修复微信同步读取 FTS 辅助库和 SQLite malformed 时导致同步不稳定的问题。</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.4.1</h3>
      <strong>接话排除名单增强</strong><br>
      <sub>2026-06-19</sub><br><br>
      <img alt="v0.4.1" src="https://img.shields.io/badge/member-exclusion-75D6FF?style=flat-square">
    </td>
    <td>
      <strong>新增</strong>
      <ul>
        <li>按群配置“排除接话成员”，被排除成员发言或 @ 机器人都会跳过。</li>
        <li>排除成员支持群员搜索，可按群昵称、昵称、alias、member username 快速过滤。</li>
        <li>新增“当前群已排除成员”标签列表，可直观看到被排除的人并一键移除。</li>
      </ul>
      <strong>优化</strong>
      <ul>
        <li>接话评分、候选扫描和最终发送执行三层统一遵守排除名单。</li>
        <li>排除匹配同时参考 member username、alias、群昵称、备注、昵称和同步联系人信息。</li>
        <li>编辑自动回复配置时，状态轮询不会再覆盖正在操作的排除名单表单。</li>
      </ul>
      <strong>修复</strong>
      <ul>
        <li>修复排除成员面板初次打开时可能一直显示“等待同步群聊列表”。</li>
        <li>修复清空排除名单后旧配置键仍残留的问题。</li>
        <li>修复搜索过滤后勾选成员时，隐藏的已排除成员可能被误删的问题。</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td align="center">
      <h3>v0.4.0</h3>
      <strong>登录守护与记忆控制台增强</strong><br>
      <sub>2026-06-19</sub><br><br>
      <img alt="v0.4.0" src="https://img.shields.io/badge/memory-console-4ECDC4?style=flat-square">
    </td>
    <td>
      <strong>新增</strong>
      <ul>
        <li>Clawbot 微信掉线通知、重复提醒、手动检查和登录确认守护。</li>
        <li>微信窗口视觉状态检测：区分 <code>login_required</code>、<code>login_pending</code> 和真实聊天界面。</li>
        <li>记忆库管理、按群导出/导入、照片库画廊、图片解析入库和失败重试流程。</li>
        <li>图片理解 Skill 的模型配置、连通性测试和上传图片测试能力。</li>
        <li>证据驱动人物画像重建、进度状态、画像标签和关系数据增强。</li>
      </ul>
      <strong>优化</strong>
      <ul>
        <li>总览宇宙、排行榜、等级视觉、不同分辨率下的布局自适应。</li>
        <li>自动回复的群组路由、蓝色 @、忽略自己消息、斗图触发和实时状态展示。</li>
        <li>群总结模板、昵称映射、记忆库检索和图片总结展示效果。</li>
      </ul>
      <strong>修复</strong>
      <ul>
        <li>修复微信掉线后被 <code>sync_worker_fresh</code> 误判为“已恢复在线”的问题。</li>
        <li>修复登录页“我知道了”和“登录”自动点击坐标，并在手机确认前保持等待状态。</li>
        <li>修复多个模式参数、Skill 参数保存后刷新回退的问题。</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td align="center">
      <h3>v0.3.1</h3>
      <strong>多架构镜像发布</strong><br>
      <sub>2026-06-18</sub><br><br>
      <img alt="v0.3.1" src="https://img.shields.io/badge/docker-amd64%20%7C%20arm64-2496ED?style=flat-square">
    </td>
    <td>
      <strong>更新内容</strong>
      <ul>
        <li>DockerHub 项目服务镜像发布为 <code>linux/amd64</code> 与 <code>linux/arm64</code> 多架构 manifest。</li>
        <li>取消微信 GUI 服务默认 <code>linux/arm64</code> 平台锁定，x86 NAS 和 Intel/AMD 服务器可自动拉取对应架构。</li>
        <li>更新 NAS、x86、ARM、Apple Silicon 部署说明。</li>
        <li>发布脚本改为默认使用 <code>docker buildx build --platform linux/amd64,linux/arm64 --push</code>。</li>
      </ul>
      <strong>验证</strong>
      <ul>
        <li>确认 <code>ghcr.io/nickrunning/wechat-selkies:0.0.12-minimal</code> 同时支持 <code>linux/amd64</code> 和 <code>linux/arm64</code>。</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td align="center">
      <h3>v0.3.0</h3>
      <strong>正式 Docker 部署包</strong><br>
      <sub>2026-06-18</sub><br><br>
      <img alt="v0.3.0" src="https://img.shields.io/badge/release-docker%20compose-34495E?style=flat-square">
    </td>
    <td>
      <strong>新增</strong>
      <ul>
        <li>生产部署向 Docker Compose 打包方案。</li>
        <li><code>.env.example</code>，避免把本地路径、密钥、运行数据写死进仓库。</li>
        <li>DockerHub 镜像工作流、本地开发 compose override、NAS/新电脑部署文档。</li>
        <li>账号目录检测、数据库 key 提取、运行数据备份、恢复、本地开发启动和镜像发布脚本。</li>
      </ul>
      <strong>调整</strong>
      <ul>
        <li>用 <code>WECHAT_ACCOUNT_DIR_NAME</code> 替代硬编码微信账号目录。</li>
        <li>控制台自动按配置发现微信数据库路径。</li>
        <li>增加 <code>host.docker.internal</code> 映射，方便容器访问宿主机模型服务。</li>
      </ul>
      <strong>安全</strong>
      <ul>
        <li>确认 <code>.env</code>、<code>config/</code>、<code>runtime/</code>、微信 key、私有数据库和备份包不会进入 Git 或镜像。</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td align="center">
      <h3>v0.2.0</h3>
      <strong>自动自由接话</strong><br>
      <sub>2026-06-15</sub><br><br>
      <img alt="v0.2.0" src="https://img.shields.io/badge/agent-auto%20reply-8E44AD?style=flat-square">
    </td>
    <td>
      <strong>新增</strong>
      <ul>
        <li>微信群自动自由接话 worker。</li>
        <li>基于评分阈值的自动发送模式。</li>
        <li>按群水位线，开启自动回复时不会翻旧账回复历史消息。</li>
        <li>Outbox 记录评分、阈值、决策、触发原因和发送确认。</li>
        <li>自动回复状态 API 与控制台配置：允许群、轮询间隔、随机延迟和模式参数。</li>
      </ul>
      <strong>调整</strong>
      <ul>
        <li>自动回复复用已验证的微信 UI 发送器：切群、粘贴、校验输入框、再发送。</li>
        <li>微信窗口操作串行化，多个群的评分和扫描可以并行覆盖。</li>
        <li>连续回复同一个群时复用当前聊天窗口，不重复搜索群名。</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td align="center">
      <h3>v0.1.0</h3>
      <strong>手动微信发送闭环</strong><br>
      <sub>2026-06-15</sub><br><br>
      <img alt="v0.1.0" src="https://img.shields.io/badge/mvp-manual%20send-F39C12?style=flat-square">
    </td>
    <td>
      <strong>新增</strong>
      <ul>
        <li>控制台生成回复后，可以手动粘贴到微信或发送到微信。</li>
        <li>支持自动切换到预设目标群，并按短关键词搜索。</li>
        <li>群切换和发送动作支持随机延迟。</li>
        <li>回复 outbox 记录草稿和发送尝试。</li>
      </ul>
      <strong>修复</strong>
      <ul>
        <li>修复预览状态残留导致回复发到上一个群的问题。</li>
        <li>修复完整群名搜索打开微信全局搜索页的问题。</li>
        <li>修复小尺寸微信窗口识别、Selkies 剪贴板粘贴和输入框校验可靠性。</li>
      </ul>
    </td>
  </tr>
</table>

## 服务架构

```mermaid
flowchart LR
  U["浏览器 · 8078"] --> W["wechat-workspace<br/>Rust + React · 内部 8079"]
  W <-->|Pelorus| A["wechat-selkies<br/>微信桌面 HTTPS 3001"]
  W <-->|规则、快照与投递| S["runtime/workspace/"]
  W -->|手动起草、简单规则| L["已配置的模型服务"]
  W -->|人格与评分、经典页面、搜索与配置| F["wechat-agent-console<br/>Python · 内部 8078"]
  F -->|人格回复与风格改写| L
  F -->|经典桌面操作与搜索辅助| A
  F --> H["经典接话、技能、图片理解与群日报"]
  A --> B["微信本地数据<br/>config/"]
  B --> C["wechat-memory-sync"]
  C --> D["runtime/memory/<br/>消息与媒体库"]
  D --> E["wechat-ai-memory<br/>长期记忆 8090"]
  D --> F
  E --> F
  D -->|只读查询| W
  E -->|只读记忆库| W
```

## 快速部署

### 新安装

需要 Docker Compose V2。微信桌面镜像提供 AMD64 和 ARM64 架构。Compose 从源码构建 Rust 工作台镜像，以及三个 Python 服务共用的应用镜像。已有部署先阅读 [NAS 迁移与回滚说明](docs/DEPLOY_NAS.md#升级与回滚)，核对旧版 `.env`、端口映射和网关。

```bash
git clone https://github.com/xiaoguiwucan/linux-wechat-agent.git
cd linux-wechat-agent
umask 077
cp .env.example .env
```

编辑 `.env`，设置非空的微信桌面网页密码 `PASSWORD`。**工作台默认只绑定本机回环地址，访问 8078 不会自动要求这个密码。** 远程访问请使用 SSH 隧道或带认证的 HTTPS 网关。经典管理服务能操作 Docker，请保护整个入口和所有 API。

```bash
docker compose config --quiet
docker compose up -d --build
docker compose ps
```

1. 打开 [微信桌面](https://localhost:3001/)，用网页凭据登录后由本人扫码。
2. 打开[工作台](http://localhost:8078/)，在“服务状态”核对连接。进入“消息中心”并确认测试群。点击会话或“在微信查找”会操作真实桌面。
3. 在“模型管理”里先用无敏感信息的短句测试已配置模型。首次联调时保持自动接话关闭，使用“AI 起草”检查正文。只有确认收件群和内容后才点击“确认发送”。
4. 微信窗口、历史消息同步与模型是三个独立环节。历史库为空时仍可读取当前窗口，手动保存快照。要验证接话，请先关闭经典自动发送器，在工作台选择“仅生成草稿”，详见[分步验证](docs/WORKSPACE.md#分步验证)。

在“系统设置”中可开启 Selkies 的“启动时自动登录”和“夜间自动重启微信”。新安装时这两项和旧版 Agent 登录守护均关闭。启用任一 Selkies 选项前，先关闭并保存旧版守护。微信在停止到启动之间保持离线，扫码和手机确认仍需本人操作。详见[登录与重启设置](docs/DEPLOY_NAS.md#登录与重启设置)。

### 选择单群接话策略

**工作台单群监听和经典多群自动发送不能同时开启。** 保持目标群在前台，微信输入框为空。Rust 通过 Pelorus 读取末条可辨认发言者的单行文字，去重后按所选策略生成草稿。自动发送时，Rust 复核规则、群聊和草稿，提交一次并检查回显。

| 策略 | 何时回复 |
| --- | --- |
| 人格与评分（新安装预选） | 沿用经典控制台的人格、别名、群与成员限制、模式门槛和频率设置。默认每 5 秒轮询，正常模式默认门槛为 38 分。查看“上次判定”了解回复或跳过的原因 |
| 简单规则 | 可设置开头触发词或勾选“无需触发词”。只有这种策略使用冷却时间。升级时缺少 `strategy` 的旧规则仍按 `simple` 执行 |

遇到预览延迟、未触发或限频，参阅[自动接话的触发条件](docs/WORKSPACE.md#自动接话的触发条件)。

工作台只向已核对的群聊发送纯文本。经典控制器仍提供独立弹窗的只读 AT-SPI 辅助识别、原生蓝色 @ 和图片操作。重名、失焦或草稿不符时停止操作。详见[控制方式与验证边界](docs/PELORUS.md)。

### 本地开发和测试

```bash
cargo test --locked --manifest-path console-rs/Cargo.toml
(cd console-rs/ui && npm ci && npm test)
python -m unittest discover -s tests
node --test tests/test_console.cjs
```

本地开发需要 Rust、C 编译工具链、Node.js、npm 和 Python。`npm test` 会构建前端并用模拟数据跑浏览器测试。Windows 可使用已安装的 Edge，其他环境可在 `console-rs/ui` 中运行 `npx playwright install chromium` 安装测试浏览器。仅构建前端可用 `npm run build`。

准备好 `.env` 后可运行 `./scripts/dev-up.sh` 构建开发镜像并启动整套服务。开发 Compose 会使用当前项目目录中的真实配置和数据，请与生产实例分开。

## 常用命令

查看服务

```bash
docker compose ps
docker compose logs -f wechat-workspace wechat-agent-console
```

只重启 Rust 工作台

```bash
docker compose restart wechat-workspace
```

完整备份和恢复前，先暂停自动接话并停止写入，详见 [NAS 升级与回滚](docs/DEPLOY_NAS.md#升级与回滚)。

```bash
./scripts/backup.sh
```

恢复已核对的停机备份

```bash
./scripts/restore.sh backups/wechat-agent-backup-YYYYMMDD-HHMMSS.tar.gz
```

## 镜像构建

在仓库根目录可分别构建两个镜像。现有 `scripts/publish-dockerhub.sh` 仅处理 Python 共用镜像。部署工作台还需要独立的 Rust 镜像。

```bash
docker build -t linux-wechat-agent:0.6.0 .
docker build -f console-rs/Dockerfile -t linux-wechat-workspace:0.6.0 .
```

使用自有镜像仓库时，请分别填写 `WECHAT_AGENT_IMAGE` 和 `WECHAT_WORKSPACE_IMAGE`，并检查两个服务的拉取策略。

## 数据与安全边界

以下内容属于私有部署数据。仓库提供的忽略规则和 Dockerfile 会排除相应的本地目录。

- `.env`
- `config/` 微信登录与原始本地数据
- `runtime/` 运行数据库、工作台规则和投递记录、消息、记忆库、密钥、媒体缓存
- `all_keys*.json`
- 模型 API Key、Tavily Key、图片理解模型 Key
- 备份包 `backups/`

请不要把备份包、工作台导出的 JSON 或运行目录公开上传。模型测试、AI 起草和自动接话会将所需文本发往所选模型服务。

## 更多文档

- [工作台与收发验证](docs/WORKSPACE.md)
- [NAS 部署指南](docs/DEPLOY_NAS.md)
- [完整功能介绍](docs/FEATURES.md)
- [DockerHub 发布说明](docs/DOCKERHUB.md)
- [GitHub Release 流程](docs/GITHUB_RELEASE.md)
- [本地开发记录](README.local.md)
