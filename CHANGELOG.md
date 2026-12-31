# Changelog

## v0.27.0 - 2026-12-31

- **实时“只记不回”归档通道**：被接话门控跳过的实时群消息（如引用其他群友但未 @ 本人、文章/转发/折叠卡片、带标题的链接/文件、多行文字）在开启本群历史同步（非 `archive` 模式）时，自动以 `source="desktop"`、`verified=true` 写入 `history_items`，进入记忆索引、自动后台提炼与双层召回。
- 严格只读边界：该通道绝不写入 `records`、`decisions`、`deliveries`、`direct_inbounds` 或 `response_lane`，绝不触发或唤醒实时回复；自动跳过自己发的消息、同名歧义成员及纯媒体占位符，并在 5 秒时间桶内幂等去重。
- 保持原有实时监听、`@`/原生引用优先与限额规则不变。

## v0.26.0 - 2026-12-31

- **历史聊天记录富文本解析与多格式大文件导入**：
  - 授权明文 SQLite（`runtime/memory/source/`）支持解析微信 `type=49` XML（引用回复 `refermsg`、文章标题/来源/摘要、文件名及扩展名），读取上限提升至 128 KiB，并在 `contact.db` 含群成员昵称表时优先使用群昵称。
  - 浏览器本地导入新增 **JSONL、CSV、微信 TXT** 单群格式及 **ChatLab 0.0.2 引用与链接标题还原**，支持最大 20 MiB / 50,000 条文件在前端预览并自动按 ≤500 条 / ≤420 KiB 分段顺序上传，支持暂停与从失败批次续传（后端单次请求限制保持不变）。
- **已核实历史记录自动后台记忆提炼**：
  - 新增独立 `history_extract_cursors` / `history_extract_retry` 游标与退避表，仅在 `semantic_extract.enabled=true` 且本群 `enabled=1 && memory_enabled=1` 时按冷却与批量上限后台提炼，实时消息始终优先；停用或关闭记忆写入时立即停止并清理游标。
  - 修复 `hs_` 历史消息证据绑定，改为按 15 分钟静默切分会话批次；`ai_people_profiles` 与 `ai_group_summaries` 改为增量合并而非覆盖。
- **双层长期记忆召回、微上下文展开与长期保留分离**：
  - 新增按群开关 `recall_public_history`（默认开启，可在「功能诊断 → 长期记忆」切换）。Layer 1 保持严格本人隔离；Layer 2 检索本群公共决定/事件、提及的同群成员画像及公开发言，并在提示词中明确标注发言人与北京时间，避免混淆个人偏好。
  - 对命中的前 2 条对话记忆自动展开 ±180 秒内已核实相邻发言作为微上下文；稳定个人偏好与成员画像可跨过 30 天保留（最长 `max(recall_days, 365)`），短期计划/事件与原始对话仍遵循 `recall_days`。
- 实时消息监听、发送链路、`@`/原生引用优先与限额规则保持不变；历史消息继续严格只读，绝不写入 `records`/`decisions`/`deliveries` 或触发回复。
- [设计与使用说明](docs/V026.md)

## v0.25.0 - 2026-12-31

- 按群历史同步与实时对账（`消息中心 → 历史同步`）：支持合并核对、仅微信桌面、仅历史库与导入，支持已补收、已去重与待核对筛选及分批进度。
- 严格只读边界：历史消息、断线补收、微信聊天记录窗和文件导入永不触发或唤醒实时回复（即使含 @本人 或引用本人）；新入站 @ 或原生引用本人继续优先必回。
- 按发生次数 1:1 去重与群窗/原生记录窗顺序核对；跨来源未核实记录保留待核对，不推断发言人。
- 长期记忆只投影经核实的补收文字，支持随停用或关闭撤回索引；历史记录不单独触发付费模型事实抽取。
- 支持可选授权明文 SQLite 来源（`runtime/memory/source/`）、单群 JSON 及 ChatLab 0.0.2 导入；新增群身份绑定与冲突拦截（`history_identity` / `identity_pending`）。
- [使用与导入说明](docs/V025.md)

## v0.24.0 - 2026-12-31

- 主动接话先拟一句，再结合自然度、补充价值、打扰风险、聊天间隔与本群近期参与情况调整门槛。支持按群关闭动态调整。
- 新增分群兴趣画像，可手动填写或从公开判断中学习，按时间衰减并合并重复发言。旧聊天不自动回填。
- 「功能诊断 → 接话习惯」增加候选句、门槛变化、评分明细和实际投递状态，支持按群关闭候选句记录。
- 修正定向交流和多人并行时普通闲聊可能绕过语义判断的问题，合并文章卡片重复标题和摘要。保留原生引用、滚动一小时最多 5 次及直接 @ 和引用本人优先规则。
- [设置与验收](docs/V024.md)

## v0.23.0 - 2026-12-30

- 由语义模型结合本群公开发言、时间间隔和发言者关系判断闲聊时机，支持双人公开讨论。保持明确 @ 和微信原生引用本人的直接回复优先。
- 新增单图视觉摘要、公众号卡片简介和核验后的折叠分享文字。图文合并优先，接话复用已有图片识别记录。
- 主动接话必须引用原消息，发送前复核作者、窗口、内容和名额。无人发言时保持安静。每群滚动一小时最多主动参与 5 次。
- 在「功能诊断 → 接话习惯」按群配置消息类型、双人参与、回看窗口、置信度和频率。[设置与核对方法](docs/V023.md)

## v0.22.0 - 2026-12-30

- 新增分群低频跟话题。只在群友发来新消息时判断公开邀聊和多人同话题讨论，使用微信原生引用，无法核实就放弃。
- 支持关闭、仅观察和低频接话。跟话题次数、最短间隔和同一话题间隔可独立设置，保留原有主动限额以及 @、引用本人和连续追问规则。详见[设置与验收](docs/V022.md)。

## v0.21.0 - 2026-12-30

- 修复已核实图文中的短问题被普通闲聊评分过滤的情况。根据图中可辨认的内容直接作答，减少寒暄、复述和无依据的细节。
- 同一人紧接着单独 @ 本人时承接前一条未答问题，优先引用原问题。已提交的回复只核对状态，避免重复发送。
- 原图导出遇到微信加载或行位置变化时重新核验。同群、同一原图和相同识别配置下合并重复推理，保留每条消息自己的图片关联。
- 保留明确 @ 本人必回规则，其他成员原生引用登录账号消息时同级处理。多条消息连续到达时，核实被挤到前面的点名和引用的实际作者，避免漏回或答错人。[看图与点名验收](docs/V021.md)

## v0.20.0 - 2026-12-30

- 修复发送回显被新消息挤到上一行后误判未发送的问题。按同一群窗的新增行、正文和引用核对，暂时无法确认时只读复查，避免重复提交。
- 微信发送时继续读取各独立群窗。核对新消息与发言人的对应关系，隔离同文、换窗、草稿与作者冲突。
- 修复先发图片、后问问题时缺少发图人和对话中断的问题。用微信原生引用卡核验非末行图片，按图片标识衔接追问。连续多图缺少明确目标时不猜测。
- 明确的看图问题可在本群配对时限内核对已收到的相邻单图。修复小图预览细节丢失、引用图片打断上一条提问，以及独立窗口的原生引用菜单伸出窗外导致投递中止的问题。
- 保留明确 @ 本人优先和各群已有接话设置。[收发核验与边界](docs/V020.md)

## v0.19.0 - 2026-12-30

- 同一位群友刚收到回复又发来识图问题和图片时，优先核对本轮图片并等待结果。对话保护期内的低分短追问可进入本群语义判断。保留明确 @ 本人优先、多人归属核验、频率限制和投递去重。
- 视觉分析支持本地小图简短描述、对话任务优先和单图复用。追问可关联同一位发言者的近期图片，无法核对时主动澄清。记忆读取支持短暂争用后的有限重试和分来源降级。
- 在「功能诊断」按群调整连续对话、记忆、视觉和异常提醒。消息处理追踪可按轮查看合并、接话理由、记忆来源、技能结果和微信回显。提醒只供核对，不触发重发。
- [设置、验证与限制](docs/V019.md)

## v0.18.1 - 2026-12-30

- 修复微信另存为失败提示与主窗口同名，导致多个群停止接收的问题。仅清理本次导出产生、能够核实归属的单文件结果提示。未取到原图仍判采集失败。
- 当主窗口缺少可核实的会话列表时，按群更新暂停原因，避免沿用“继续收件”的旧状态。
- 短暂中断后重新核对独立消息来源的近期 @。长时间中断后的历史图文仍需人工确认，核对记录、原图和原生引用后才可补回。

## v0.18.0 - 2026-12-30

- 在[接话习惯](docs/VISION.md#接话习惯)按群设置偏好话题，调整兴趣、安静时长和已有答复对主动接话的影响。保留明确 @ 本人必回、名单和暂停保护。
- 支持按群为明确 @ 本人和看图提问优先使用微信原生引用。仅确定尚未提交的 @ 回复可在时限内重试，发送结果不明时不重发。
- 区分先提问后发图、先发图后补文字和看图后追问。明确要求看图时可以等待同一人发图，为迟到图片单独设置配对时限。
- [多群调度](docs/VISION.md#多群调度)可配置群窗隔离、异常重试间隔和跨来源去重时长。历史补收支持[限定核验页数](docs/RECOVERY.md#能补到哪些内容)，遇到冲突停止。
- 消息处理追踪可从接话判断、生成回复和微信投递直接返回本群接话设置。诊断页按群保存改动，标出默认值、参数范围和越界字段。

## v0.17.0 - 2026-12-30

- 新增[消息处理追踪](docs/WORKSPACE.md#消息处理追踪)。从运行日志或功能诊断进入，按群、阶段和结果查看耗时、错误和跳过原因。追踪不记录消息正文，重启工作台后清空。
- 启用自动接话的群在微信主会话列表中可见时，可自动打开独立群窗口。工作台同时核对窗口标题和主列表。核验失败时回到会话预览流程，继续保护同名群、草稿和弹窗。
- [分群诊断](docs/VISION.md#按群设置)可独立开关群窗口监听、追踪和自然看图回复，并调整分析图最长边、原图重试次数、图文合并等待和看图追问时长。缩放分析图会保留原图。

## v0.16.0 - 2026-12-30

- 新增[掉线守护与历史补收](docs/RECOVERY.md)。守护依据微信登录窗口连续确认掉线和恢复，支持冷却、单次掉线尝试上限、仅站内记录和外部提醒。同步停滞独立提示。
- 新装默认启用 Selkies 启动自动登录，关闭夜间重启和持续守护。守护与上游启动、定时维护协同工作，保留已有桌面配置。
- 「功能诊断 › 在线与补收」提供分群回溯时长、单次条数、立即补收及明细。可核对可见会话与已有归档，补收记录独立存储，历史 @ 本人只待核对，实时 @ 本人仍按原规则处理。
- 支持从微信可见历史消息另存图片，缺少作者时可核对微信原生聊天记录后人工选择成员和时间。复核群、消息位置与权限后入库，已识别的重复图片不覆盖。按本群视觉设置分析。桌面繁忙时补图延后重试，核实原件后才计入已补收。
- 补充同群、同一发言者的短句追问关联检查。自动关联要求时间窗口内只有一张可核实的微信原图。

## v0.15.0 - 2026-12-30

- 新增[功能诊断与分群配置](docs/VISION.md)，分开展示已配置、实际运行和待验证，支持无文字图形自检。
- 在微信 Linux 桌面核对群、唯一发言人和消息后原生另存图片。支持本地视觉模型、OCR 与自定义图片模型。微信图片、人工上传和自动回复的归属分别核验。
- 按群和对话对象召回历史对话、事实、成员画像、事件、群摘要及图片描述。支持回溯窗口、置信度、相关性、条数和时间衰减。
- 分群排队并行处理，微信操作串行复核，保留 @ 本人优先与引用校验。可调整每群容量、等待有效期和生成超时。
- 微信图片草稿撑高输入框时，核验原消息控件、群标题和会话预览是否保持一致。不同用户的并行对话按确认回执恢复，容忍本机时间戳前后偏差不超过 2 秒。

## v0.14.0 - 2026-12-30

- 工作台切页先显示导航和可用面板，通知、登录及服务探测独立加载。保存后使旧请求失效，防止切群时数据错位。
- 已核验群和带发言者的近期来信可独立进入记忆、消息检索、照片库和日报。按群记录抽取进度，空库等待，出错后逐群延迟重试。
- 扩展页分开显示注册、启用、自动触发和真实运行结果。人格接话可以响应明确的定向技能请求，发送前重新核验群名、消息和配置。
- 联网搜索支持必应 RSS 及 Tavily，表情支持本地生成。公众号支持标题、来源和粘贴摘录。照片库支持分群导入原图、去重和中英文 OCR。
- 参阅[技能与数据来源说明](docs/WORKSPACE.md#技能与数据来源)。原图、视觉模型、可访问的文章及第三方服务仍有独立的使用条件。

## v0.13.0 - 2026-12-30

- 为启用接话的群增加独立的桌面通知、AT-SPI 会话事件和可选的本地明文归档增量读取。只在真机上逐条核对后使用，后台显示连接状态和匹配数量。
- 同一群内按成员保留独立的对话、已确认的回复和任务条件。默认同时跟进 3 人，可设置 1 至 12 人。明确 @ 本人优先于主动接话名额和氛围限制。
- 多人穿插时用微信原生引用核对发言人和原文。消息中心支持手动引用最新一条可验证消息。禁止将无法确认的引用改发普通文本。
- 群设置新增观察时间、热聊门槛和发言占比。在本群会话查看判定原因。修正多人分别补充出门条件和回答设备型号时的对话衔接。

## v0.12.1 - 2026-12-30

- 对明确点名的出门时间问题，缺少到达时间或路程时等待同一位成员补充，条件齐全后恢复快速回应。固定等待、关闭合并和每群时长上限仍然生效。
- 记住到达时间、通勤时长和提前量，按成员和当前任务分开更新。已知条件能确定出门时间时，在发送前核对结果。补条件时避免重复追问。
- 区分微信引用、正文和撤回提示。只看新正文里的提及，避免把他人的条件带入当前任务。新增短间隔、跨轮补充、换人和引用回归测试。

## v0.12.0 - 2026-12-30

- 微信空闲时通过「选择一个已有群」自动发现群聊。成功核验后每 10 分钟再次检查。新发现的群不会自动开启接话。
- 群人数不变也会复查名单，默认间隔 30 分钟，可用 `WORKSPACE_ROSTER_REFRESH_SECS` 调整。遇到新消息或待处理回复时优先接话。群组页显示目录核验时间、名单同步时间和监听状态。
- 单群和多群共用监听流程。停留在其他可核验的聊天时，工作台也能根据会话预览切群。在支持的导航页面，可以自动回到聊天页。已识别的同名群暂停同步与接话。
- 修正微信窗口与控件树缩放不同导致的点击偏差。升级时请同步更新 Rust 桌面助手。可见预览、焦点、草稿等限制见[多群监听](docs/WORKSPACE.md#多群监听)。

## v0.11.1 - 2026-12-29

- 自动记住在微信前台核验的群，首次发现、人数变化或名单不完整时自动读取。无需配置自动回复，也不会更改群接话模式。
- 修复折叠成员列表末项为“添加”导致整份名单读取失败的问题。展开并滚动时按重叠顺序合并，保留同昵称成员，缺失或不确定时保留上次有效结果。
- 群目录自动刷新，展示等待读取、部分名单、同步进度和失败重试。刷新时保留选群和搜索条件。

## v0.11.0 - 2026-12-29

- 侧栏保留七个常用入口，工作概览加入快速上手。接话分为概览、群设置、接话模拟、记录与草稿。全局策略、人格和系统设置按任务分区。
- 新增群组与成员目录，可从消息中心点击人数进入。核验当前群后可读取成员名单，并显示来源、人数、完整性和采集时间。保留同名昵称，区分名单与近期发言人。
- 修正任务按人数合并条件时覆盖其他日期的问题。不同星期与时段分别保留，同一日期的修订只更新该项。
- 简短问候不带入旧任务。对同一发言者回复后的口语能力追问，按群配置核对语义，区分话题切换和结束语。追问优先答新增内容，开发提议先说所需数据和接入方式。技能管理中的联网搜索仍需手动运行。
- 保留按群独立配置、@ 本人优先和原有接话模式。升级方式和限制见[快速上手](docs/WORKSPACE.md#快速上手)。

## v0.10.0 - 2026-12-29

- 接话前按消息内容选择等待时间。完整提及快速回应，单独点名等待正文，需求与条件允许连续补充。可按群开启发言间隔学习。
- 同一成员在已确认对话中提出具体任务时可直接承接。对含蓄需求增加定向语义判断，保留原评分门槛和明确 @ 本人优先规则。
- 分别设置普通追问、换题、未答补充和任务时限。可查看原始目标、条件和后续修订，结束或换人时停止沿用。
- 支持分群设置问候长度、近期措辞参考、重复表达控制和简单点名超时应答。任务回复超时保留待答状态，不自动重复投递。
- 工作台增加实时合并队列、会话剩余时间、语义判断依据和任务详情，新增三个模拟场景。参见[工作台指南](docs/WORKSPACE.md#看懂每一轮的判定)。

## v0.9.0 - 2026-12-29

- 将对话对象和话题分开判断。支持同一成员在闲聊中换话题、补充条件和自然收尾。未答公开求助保留主动限频，明确 @ 本人优先。
- 支持合并有同一发言人证据的连续文字。每群分别设置静默时长、最长等待和条数上限。合并不改变真实窗口和发送复核。
- 高置信度的公开求助可以缩短主动间隔，聊天繁忙时延长间隔。继续保留主动、被动两套独立额度和按回显计数。
- 日常闲聊和具体问题可分别限制长度，支持按群调整自然语气和减少客服套话。
- 新增可点击的会话时间线、判定路径、六种模拟场景和移动端布局。新增的判定记录含发言人与原话，工作台按群保留 30 天，旧记录保留原有信息。
- 工作台镜像与桌面辅助程序使用同一构建，升级见 [NAS 部署与回滚](docs/DEPLOY_NAS.md#升级与回滚)。

## v0.8.0 - 2026-12-29

### 分群对话与人格

- 人格策略可按群识别同一成员的追问、判断对话对象和话题关联，分别设置跟进时长与上下文衰减的四个时间点。可用自定义上轮问答模拟，也能查看近期判定依据。
- 主动接话与被动回复分别设置最小间隔、每小时上限和连续回复上限。明确 @ 本人跳过评分和两组限频，保留群身份、成员排除、暂停和投递核对。
- 每个群可绑定人格卡、填写完整人格或补充要求，调整回复长度、反问、表情、幽默、口语、续聊、简短回复、群内和成员熟悉度及按字数计算的打字延时。

### 工作台与服务

- 由 Rust 处理后台配置、人格与模型请求、群记忆管理、技能管理和自动收发，React 提供界面。长期记忆索引使用独立的 Rust 进程，微信桌面与 Python 历史同步仍为独立组件。详见[服务分工](docs/WORKSPACE.md#服务分工)。
- 日报按北京时间统计已同步的群记录，由 Rust 生成中文长图。发送前复核来源群和接收群。技能管理兼容原有图片上传、消息 UID、模型选择和权限名称，试运行不会提交到微信。
- 升级时核对持久化目录、旧规则和模型配置。先在测试群模拟与检查草稿，再按群核对真实投递。参阅[升级与回滚](docs/DEPLOY_NAS.md#升级与回滚)。

## v0.7.0 - 2026-12-29

### 多群监听与回复策略

- “自动接话”改为按群保存规则。每个群可独立关闭、只生成草稿或自动发送，支持逐群停止和全部停止。新安装默认关闭，兼容已有单群规则。
- Rust 通过 Pelorus 观察当前群与可见会话的新未读预览，优先核对提及，再轮流处理其他候选群。切换前后核对会话和正文，遇到重名、草稿、搜索或弹窗暂停。首次读取只记录当前状态，不对历史补发。
- 人格策略可分群设置本人昵称、门槛、限频、跟进、语义判断和回复延迟。可查看判定理由，使用接话模拟与回复调试。简单规则保留触发词和冷却时间。
- 多群模式会改变微信前台会话，即使只生成草稿也可能清除未读标记。隐藏会话、过快刷屏或预览不全可能漏接。工作台投递仍限已核对的群聊纯文本，具体条件见[工作台指南](docs/WORKSPACE.md#多群监听)。

### 管理与部署

- Rust 和 React 工作台统一提供消息、策略、人格、模型、群记忆、记忆数据库、照片库、技能、通知和系统管理入口。Python 保留内部策略、配置、数据及桌面辅助服务。
- Docker Compose 同步更新 `linux-wechat-workspace:0.7.0` 与 `linux-wechat-agent:0.7.0`。宿主机 8078 映射至 `wechat-workspace:8079`。升级前停止自动发送并备份配置、运行数据和规则，见[升级与回滚](docs/DEPLOY_NAS.md#升级与回滚)。

## v0.6.0 - 2026-12-29

### Rust 管理工作台

- 新增 Rust、Axum 和 React 工作台。浏览器沿用 8078 入口，内部转至 `wechat-workspace:8079`。Python 内部服务继续处理部分设置写入和桌面辅助操作。
- 消息中心读取 Pelorus 可见会话和消息，支持精确打开群聊、复制、保存当前快照、引用消息起草回复和二次确认发送群文本。复核窗口、会话、最近消息和输入框，投递结果不明确时保留记录并停止重试。
- 模型管理沿用现有配置。手动起草和简单规则由 Rust 直接请求兼容 OpenAI 的聊天模型，变更地址需重新提供密钥。私有模型服务通过 `MODEL_ALLOWED_ORIGINS` 指定可信来源。

### 单群自动接话

- 可为当前群绑定登录账号的昵称。优先回应明确 @ 本人的文字，排除其他成员和全体提及。换群时清空旧绑定。普通规则保留原有评分与频率设置。

- 新安装默认关闭自动接话，预选“人格与评分”（`persona`）。旧规则缺少 `strategy` 时继续按“简单规则”（`simple`）执行，触发词和冷却时间只对简单规则生效。工作台单群监听与其他自动发送程序互斥。
- 人格策略沿用 Agent 启用状态、维护暂停、允许群、成员排除、人格、别名、评分和发送延时。默认轮询间隔为 5 秒，正常模式默认门槛为 38 分。“上次判定”展示分数、门槛和回复或跳过的原因。
- 启用非零频率限制后，按本群工作台已确认的自动投递计算最小间隔和过去一小时的次数。收到一条没有回复的消息后，连续回复计数重置。
- Rust 读取 Pelorus 可见消息，负责去重、保存草稿、写入、提交和核对桌面回显。内部 Python 接口 `POST /internal/workspace/plan` 读取策略、判分、调用模型和改写风格，不操作微信。
- 修复未读条数标记导致群成员识别失败的问题。末条单行正文先于会话预览刷新时，若可见消息保持不变，最多再核对两轮。工作台只发送纯文本，原生蓝色 @ 和图片操作仍由Python 控制器提供。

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
