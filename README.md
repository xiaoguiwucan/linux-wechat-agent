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
  <img alt="Version" src="https://img.shields.io/badge/Version-v0.27.0-00A86B?style=for-the-badge">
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

WeChatAgent v0.27.0 在 v0.26.0 基础上新增实时“只记不回”归档通道（自动将引用他人、分享/折叠卡片、带标题链接/文件及多行文字收入历史记忆而不触发回复），并持续增强历史聊天记录富文本解析、多格式大文件分段导入、已核实历史的受控自动记忆提炼，以及双层长期记忆召回（本人层 + 本群公共历史层）、微上下文展开与长期偏好保留。通过 Rust 和 React 工作台统一管理微信消息、自动接话、历史同步、群记忆、技能和系统设置。登录微信后，可在“消息中心”查看当前窗口、起草回复、核对投递和按群对账历史消息。在“自动接话”为不同群分别设置关闭、仅生成草稿或自动发送。**新安装默认关闭自动接话与按群历史同步。**

[工作台使用指南](docs/WORKSPACE.md) · [消息处理追踪](docs/WORKSPACE.md#消息处理追踪) · [NAS 部署与回滚](docs/DEPLOY_NAS.md) · [更新日志](CHANGELOG.md)

> 默认不会把模型密钥、微信数据库、登录数据、运行记忆上传到 GitHub 或镜像。新机器部署后需要自己登录微信并配置模型。

## 功能总览

| 模块 | 能力 |
| --- | --- |
| 工作概览 | 查看桌面连接、当前会话、模型、接话规则、今日收发数量和最近投递 |
| 消息中心 | 读取可见消息、精确切换会话、保存快照、引用消息交给模型起草、原生引用回复、确认群文本发送 |
| 群组与成员 | 自动读取微信的已有群目录，空闲时分群复查名单。可搜索群名和成员，查看核验时间与接话状态 |
| 多群接话 | 按群设置策略。根据当前聊天和可见会话预览发现新消息，按需切群核对，显示判定理由 |
| 记录与日志 | 分开查看工作台记录、历史消息、事实和会话，恢复草稿，核对投递状态，筛选并导出本页 JSON |
| 浏览器微信 | 通过 `wechat-selkies` 在浏览器操作 Linux 微信，HTTPS 端口 `3001`，容器间访问 Pelorus 使用 `3000` |
| 桌面设置 | 启动时自动登录、按需夜间重启、持续检查登录状态并限制重试次数 |
| 聊天同步 | 实时收信读取微信窗口、通知和 AT-SPI。可选的历史同步服务需另行配置账号和授权数据源，仅做只读对账与增量导入，永不触发或唤醒实时回复 |
| [历史同步](docs/V025.md) | 在「消息中心 → 历史同步」按群开启合并核对、仅微信桌面或仅历史库与导入，支持已补收/已去重/待核对筛选、分批进度与单群 JSON / ChatLab 0.0.2 导入；严格只读，不触发实时回复 |
| 长期记忆 | 消息索引、事实库、人物画像、群摘要、知识图谱、关系视图 |
| [接话习惯](docs/VISION.md#接话习惯) | 偏好话题、安静加分、已答减分、原生引用与未提交的 @ 回复重试 |
| 人格与评分 | 按群判断对话对象和话题，分别限制主动接话和被动回复。可设置群人格、熟悉度和打字速度，并模拟追问 |
| 技能系统 | 支持 `SKILL.md` 和 OpenAPI 描述导入、技能启停、配置、试运行、导出和运行日志 |
| 内置技能 | 网络搜索、斗图发图、公众号标题识别、图片理解 |
| 群日报 | 根据已同步的群消息生成日报长图，确认后粘贴或发送到指定群 |
| 图片记忆库 | 群图解析、标签入库、画廊展示、失败重试、按群导入导出 |
| 系统管理 | 掉线守护、站内或外部提醒、服务状态、运行日志和[消息处理追踪](docs/WORKSPACE.md#消息处理追踪) |
| 在线与补收 | 查看最近在线、收发时间和分群补收明细，核对历史图片归属 |
| 数据维护 | 按群导出/导入、全量备份、运行数据恢复 |

## 版本更新

> 每一个发布版本都必须写入 `CHANGELOG.md`。发布脚本会自动检查更新日志，缺少对应版本记录会拒绝发布镜像。

<table>
  <tr>
    <td width="20%" align="center">
      <h3>v0.25.0</h3><strong>按群历史同步与实时对账</strong><br>
      <sub>2026-12-31</sub><br>
    </td>
    <td>
      在「消息中心 → 历史同步」按群核对桌面、聊天记录窗、历史库和单群 JSON / ChatLab 0.0.2 导入，区分已补收、已去重与待核对。历史记录严格只读，即使含 @本人 或引用本人也永不触发实时回复。<br>
      <a href="docs/V025.md">查看使用与导入说明</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.24.0</h3><strong>按群判断接话时机</strong><br>
      <sub>2026-12-31</sub><br>
    </td>
    <td>
      先拟一句，再看有没有新意、会不会打断别人。按群调节积极度、兴趣和门槛，在工作台查看候选句、判断依据和投递结果。<br>
      <a href="docs/V024.md">查看分群设置和判断说明</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.23.0</h3><strong>智能跟话题</strong><br>
      <sub>2026-12-30</sub><br>
    </td>
    <td>
      支持普通闲聊、单图、公众号卡片和折叠文字。模型参考同群的公开上下文，判断双人聊天能否加入。主动参与必须引用原消息，每群每小时最多 5 次。<br>
      <a href="docs/V023.md">按群调整接话时机和频率</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.22.0</h3><strong>低频跟话题</strong><br>
      <sub>2026-12-30</sub><br>
    </td>
    <td>
      只在有新消息时参与公开讨论，使用微信原生引用，每群可单独设置次数和间隔。可先观察判断结果，保留 @ 和原生引用本人的优先级。<br>
      <a href="docs/V022.md">跟话题设置与验收</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.21.0</h3><strong>看图提问与补充点名修复</strong><br>
      <sub>2026-12-30</sub><br>
    </td>
    <td>
      先发图再问“这是啥啊”时，按已核实的图文处理。同一人紧接着单独 @ 时承接原问题，避免重复回复。原图导出遇到界面变化会重新核验，同群同图可复用识别结果。<br>
      <a href="docs/V021.md">看图与点名验收</a> · <a href="docs/V019.md">分群设置</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.17.0</h3><strong>独立群窗与消息追踪</strong><br>
      <sub>2026-12-30</sub><br>
    </td>
    <td>
      打开「消息处理追踪」查看各群从接收、看图、判断到投递的进度和耗时。在「功能诊断」按群设置独立窗口监听、追踪和看图回复。独立群窗仅用于微信主列表可见且已启用接话的群。
      <a href="docs/WORKSPACE.md#消息处理追踪">排查消息未回复</a> · <a href="docs/VISION.md#按群设置">调整分群设置</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.16.0</h3><strong>掉线守护与历史补收</strong><br>
      <sub>2026-12-30</sub><br>
    </td>
    <td>
      「系统设置」可持续检查微信登录状态，支持站内记录和外部提醒。「功能诊断 › 在线与补收」可按群查看补收明细、核对历史图片。补收不会自动回复旧消息。
      <a href="docs/RECOVERY.md">配置、迁移与验收</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.15.0</h3><strong>分群视觉与记忆</strong><br>
      <sub>2026-12-30</sub><br>
    </td>
    <td>
      在“系统设置 → 功能诊断”检查原图、视觉模型、长期召回与各群处理队列。微信原生保存图片，支持本地多模态模型、OCR 和自定义模型。
      <a href="docs/VISION.md">配置与验收步骤</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.14.0</h3><strong>群记忆与技能运行</strong><br>
      <sub>2026-12-30</sub><br>
    </td>
    <td>
      工作台选择菜单后先显示操作区。已核验的群可直接管理来信记忆。四项内置技能分别显示运行结果与触发条件，照片库支持上传原图和本地中英文 OCR。
      <a href="docs/WORKSPACE.md#技能与数据来源">使用条件与验证方法</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.13.0</h3><strong>多人接话与原生引用</strong><br>
      <sub>2026-12-30</sub><br>
    </td>
    <td>
      在「自动接话 → 群设置 → 多人接话与引用」为每个群设置跟进人数、引用方式、消息来源和发言占比。多人交错提问时，工作台按成员保留条件，通过微信原生引用核验回复对象。明确 @ 本人不受氛围和主动接话名额限制。
      <a href="docs/WORKSPACE.md">设置与验证</a> · <a href="docs/PELORUS.md">消息来源与核验范围</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.12.1</h3><strong>群目录与跨会话监听</strong><br>
      <sub>2026-12-30</sub><br>
    </td>
    <td>
      工作台空闲时自动读取微信的已有群目录，每 10 分钟复核一次。即使人数不变，也默认每 30 分钟复查名单。接话优先，资料同步可以顺延。只启用一个群时，也可以停留在其他聊天。新发现的群不会自动启用接话。
      <a href="docs/WORKSPACE.md#群组与成员的数据范围">查看同步范围</a> · <a href="docs/WORKSPACE.md#多群监听">设置跨会话监听</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.11.1</h3><strong>自动识别微信群和成员</strong><br>
      <sub>2026-12-29</sub><br>
    </td>
    <td>
      在微信打开目标群，工作台自动记住已核验的群，空闲后读取名单。大群支持展开折叠列表和跨屏拼接，显示读取进度。新群保持未配置接话。
      <a href="docs/WORKSPACE.md#群组与成员的数据范围">查看同步范围</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.11.0</h3><strong>精简工作台与群成员目录</strong><br>
      <sub>2026-12-29</sub><br>
    </td>
    <td>
      <ul>
        <li>七个常用入口，首页提供快速上手。全局策略、人格、系统设置分区操作。</li>
        <li>在群组与成员里搜索已知群，核对当前微信群人数，按需读取群成员昵称。</li>
        <li>按群查看接话判定、设置、模拟和草稿。明确 @ 本人仍优先回复。</li>
      </ul>
      <a href="docs/WORKSPACE.md#快速上手">查看设置与示例</a>
      <img alt="群组与成员目录，使用模拟数据" src="docs/images/v0110-groups.png">
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.10.0</h3><strong>任务跟进与自适应等待</strong><br>
      <sub>2026-12-29</sub><br>
    </td>
    <td>
      <ul>
        <li>每群可以独立设置不同消息的等待时长、任务与追问窗口、语义判断和说话习惯。</li>
        <li>在工作台查看合并进度、当前目标、累计条件、判定依据和微信回显。</li>
        <li>明确 @ 本人仍优先回复，换人或转问他人时不沿用上一位成员的任务。</li>
      </ul>
      <a href="docs/WORKSPACE.md#看懂每一轮的判定">查看设置与示例</a>
      <img alt="模拟数据演示任务跟进和实时合并" src="docs/images/v0100-session-desktop.png">
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.9.0</h3><strong>会话节奏与判定时间线</strong><br>
      <sub>2026-12-29</sub><br>
    </td>
    <td>
      <ul>
        <li>同一成员可以自然换话题，也可以分条补充问题。发言人和上下文经核对后再合并回复。</li>
        <li>高把握的公开求助可提前回应，群聊繁忙时减少主动插话。明确 @ 本人优先。</li>
        <li>每群可独立设置会话、合并、冷却和自然语气。查看时间线、切换模拟场景，追踪每轮决定与微信回显。</li>
      </ul>
      <a href="docs/WORKSPACE.md#看懂每一轮的判定">查看设置与示例</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.8.0</h3><strong>分群对话与人格</strong><br>
      <sub>2026-12-29</sub><br>
    </td>
    <td>
      <ul>
        <li>追问同时考虑对话对象、话题和间隔。主动接话、被动回复独立限频，明确 @ 本人优先。</li>
        <li>每个群可选人格、调整表达习惯和成员熟悉度。用自定义上轮对话试验规则，在判定历史中查原因。</li>
        <li>Rust 接管配置、人格、记忆管理、技能管理与自动收发，React 提供界面。历史同步和记忆索引独立运行。</li>
      </ul>
      <a href="docs/WORKSPACE.md#人格与评分">配置群策略</a> · <a href="docs/DEPLOY_NAS.md#升级与回滚">升级与回滚</a>
    </td>
  </tr>
  <tr>
    <td width="20%" align="center">
      <h3>v0.7.0</h3><strong>多群自动接话</strong><br>
      <sub>2026-12-29</sub><br>
    </td>
    <td>
      <ul>
        <li>同一工作台管理多条群规则，可单独停止或全部停止。空闲时保持当前会话。</li>
        <li>按群设置本人昵称、评分、限频与跟进。支持查看判定、模拟接话和调试回复。</li>
        <li>群记忆、记忆数据库、照片库、技能和通知在工作台内管理。Docker 部署需同步更新 Rust 与 Python 镜像。</li>
      </ul>
      <a href="docs/WORKSPACE.md#多群监听">配置多群监听</a> · <a href="docs/DEPLOY_NAS.md#升级与回滚">升级与回滚</a>
    </td>
  </tr>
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
        <li>拆分 Rust 工作台和 Python 内部服务。升级时需要同步更新两份镜像及网关目标。</li>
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
  I["wechat-controller-install<br/>首次准备控制程序"] --> A
  W <-->|规则、快照与投递| S["runtime/workspace/"]
  W -->|语义判断、起草和人格回复| L["已配置的模型服务"]
  W <-->|配置、人格和技能管理| F["runtime/agent-console/"]
  A --> B["微信本地数据<br/>config/"]
  B --> C["wechat-memory-sync<br/>独立历史同步 · Python"]
  C --> D["runtime/memory/<br/>消息与媒体库"]
  D --> E["wechat-ai-memory<br/>Rust 索引器 · 8090"]
  D -->|已同步的群消息| W
  E --> G["runtime/ai-memory/<br/>索引与长期记忆"]
  G <-->|记忆管理| W
```

## 快速部署

### 新安装

需要 Docker Compose V2。微信桌面镜像提供 AMD64 和 ARM64 架构。Compose 从源码构建两个镜像。工作台、索引器与控制程序共用 Rust 镜像，历史消息同步单独使用 Python 镜像。已有部署先阅读 [NAS 迁移与回滚说明](docs/DEPLOY_NAS.md#升级与回滚)，核对旧版 `.env`、端口映射和网关。

```bash
git clone https://github.com/xiaoguiwucan/linux-wechat-agent.git
cd linux-wechat-agent
umask 077
cp .env.example .env
```

编辑 `.env`，设置非空的微信桌面网页密码 `PASSWORD`。**工作台默认只绑定本机回环地址，访问 8078 不会自动要求这个密码。** 远程访问请使用 SSH 隧道或带认证的 HTTPS 网关。请保护整个工作台入口和所有 API。

```bash
docker compose config --quiet
docker compose up -d --build
docker compose ps
```

1. 打开 [微信桌面](https://localhost:3001/)，用网页凭据登录后由本人扫码。
2. 打开[工作台](http://localhost:8078/)，在“服务状态”核对连接。进入“消息中心”并确认测试群。点击会话或“在微信查找”会操作真实桌面。
3. 在“模型管理”里先用无敏感信息的短句测试已配置模型。首次联调时保持自动接话关闭，使用“AI 起草”检查正文。只有确认收件群和内容后才点击“确认发送”。
4. 微信窗口、历史消息同步与模型是三个独立环节。历史库为空时仍可读取当前窗口、保存快照。历史同步、断线补收和文件导入严格只读，不会触发或唤醒实时回复。验证自动接话前，先停用其他自动发送程序，在工作台选择“仅生成草稿”，详见[分步验证](docs/WORKSPACE.md#分步验证)。

新安装默认开启 Selkies 启动自动登录，关闭夜间自动重启和持续掉线守护。已有部署以保存的桌面配置为准。需要持续检查时，在「通知设置」核对提醒方式，再到「系统设置 › 掉线守护」开启。扫码和手机确认仍需本人完成。恢复登录后可在「功能诊断 › 在线与补收」按群核对遗漏的消息和图片。详见[登录与重启设置](docs/DEPLOY_NAS.md#登录与重启设置)和[补收步骤](docs/RECOVERY.md)。

### 配置自动接话

1. 在“消息中心”打开一个群名唯一、获准测试的群，核对群名和成员数。保持微信在前台，输入框为空，关闭搜索和弹窗。
2. 打开“自动接话”，点“使用当前群”，选择“仅生成草稿”和策略，保存规则。用另一名成员的账号发一条新问题，核对“上次判定”和草稿。
3. 要管理多个群，逐个打开并保存规则。建议置顶常用群，便于微信显示新消息预览。允许自动发送时，逐群输入完整群名确认。离开浏览器后规则仍运行，需停用所有群时点“全部停止”。

| 策略 | 何时回复 |
| --- | --- |
| 人格与评分（新安装预选） | 结合“全局接话策略”“人格设置”和群内单独配置判断。正常模式默认门槛为 38 分。明确 @ 本人优先，仍受排除名单与暂停等条件限制 |
| 简单规则 | 按开头触发词或“无需触发词”执行。冷却时间只对这种策略生效。旧规则缺少 `strategy` 时仍按 `simple` 执行 |

**监听范围取决于微信桌面。** 单群和多群都可以从其他可核验的聊天切到目标群。微信停留在支持的导航页面时，工作台可自动返回聊天页。保持微信主窗口可见且有焦点，避免留下草稿、搜索内容或弹窗。打开群可能清除未读标记，名单复查与草稿模式也可能切群。会话始终不可见、连续刷屏或预览不完整时可能漏接；历史消息、断线补收、聊天记录窗和文件导入严格只读，即使含 @本人 或引用本人也不会触发或唤醒实时回复，也不会补发。详见[多群监听](docs/WORKSPACE.md#多群监听)、[自动接话的触发条件](docs/WORKSPACE.md#自动接话的触发条件)和[按群历史同步](docs/V025.md)。

选择“人格与评分”后，先填写“我在本群的昵称”，再按需开启“连续对话”。希望少插话又能跟上追问时，可在“回复频率与发送延时”点“填入建议限额”，在“接话模拟”试一组连续问答，核对结果后保存。**明确 @ 本人时跳过评分和两类限频**，暂停、排除名单和群身份核对仍生效。详见[群人格、时间衰减和限频](docs/WORKSPACE.md#人格与评分)。

规则保存后，从「群设置 › 接话习惯与功能诊断」进入[分群配置](docs/VISION.md#按群设置)。看图问题可在「原图与视觉」调整等图时长和迟到图片配对时限。不同群的窗口和消息去重策略在「多群调度」中调整。保存会重置本群待处理任务，建议先确认队列空闲。

自动接话支持群聊文字和微信原生引用，引用时会在输入前和提交前核对原作者及正文。识别收到的 @ 本人与发出微信原生蓝色 @ 是两项独立能力。详见[控制方式与验证边界](docs/PELORUS.md)。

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
docker compose logs -f wechat-workspace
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

在仓库根目录可分别构建两个镜像。现有 `scripts/publish-dockerhub.sh` 仅处理历史同步镜像。工作台、记忆索引和桌面控制程序使用同一个 Rust 镜像。

```bash
docker build -t linux-wechat-agent:0.25.0 .
docker build -f console-rs/Dockerfile -t linux-wechat-workspace:0.25.0 .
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
- [按群历史同步与导入](docs/V025.md)
- [掉线守护与历史补收](docs/RECOVERY.md)
- [分群视觉和长期记忆](docs/VISION.md)
- [NAS 部署指南](docs/DEPLOY_NAS.md)
- [完整功能介绍](docs/FEATURES.md)
- [DockerHub 发布说明](docs/DOCKERHUB.md)
- [GitHub Release 流程](docs/GITHUB_RELEASE.md)
- [本地开发记录](README.local.md)
