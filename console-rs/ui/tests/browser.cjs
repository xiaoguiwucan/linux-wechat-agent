// Run after npm run build. All assets and API responses come from this process.
// No development server, WeChat instance, external model or credentials required.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { chromium } = require('playwright')

const origin = 'https://workspace.invalid'
const root = path.resolve(__dirname, '../build')
const primary = '离线演练甲群'
const other = '离线演练乙群'
const question = '几点交接？'
const unrelated = '无关消息不应传给模型'
const suggestion = '明天九点交接，请提前准备。'
const archived = '从归档恢复的测试草稿'

async function browserTest() {
  assert.ok(fs.existsSync(path.join(root, 'index.html')), '请先运行 npm run build')
  const executablePath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH
  const channel =
    !executablePath && !fs.existsSync(chromium.executablePath()) && process.platform === 'win32'
      ? 'msedge'
      : undefined
  const browser = await chromium.launch({
    headless: true,
    executablePath,
    channel,
    args: ['--disable-background-networking', '--host-resolver-rules=MAP * ~NOTFOUND'],
  })
  try {
    const ctx = await browser.newContext({
      viewport: { width: 1340, height: 860 },
      serviceWorkers: 'block',
      offline: true,
    })
    let decisionReads = 0
    let latestDelivery = 'draft'
    const mergeFeed = { items: [], versions: {} }
    const queueItem = {
      chat: other,
      parts: 3,
      elapsed_ms: 1700,
      remaining_ms: 3300,
      wait_ms: 5000,
      reason: '任务条件仍在补充，等待说完',
    }
    const foreign = { ...queueItem, chat: primary, reason: '外群排队' }
    const fixtureTask = {
      task_topic: '月度汇总表',
      task_goal: '用宏把多张表合并成一份月报',
      task_constraints: ['保留各表表头', '按日期排列', '只汇总本月数据'],
    }
    const source = {
      enabled: true,
      connected: true,
      notifications: true,
      atspi: true,
      archive: false,
      events: 24,
      matched: 19,
      last_at: Date.parse('2026-06-15T02:10:32Z') / 1000,
    }
    const sends = [],
      generations = [],
      rules = [],
      managed = new Map(),
      simulations = [],
      removed = [],
      errors = []
    let stopped = 0
    let chat = primary,
      revision = 'r1',
      uncertain = false,
      tailAuthor = '小禾',
      repeated = false,
      desktopDraft = false
    const snapshot = () => ({
      ok: true,
      logged_in: true,
      focused: true,
      verified: true,
      group: true,
      members: 4,
      active: chat,
      editable: true,
      revision,
      draft: desktopDraft,
      popup: false,
      searching: false,
      window_id: 9,
      sessions: [primary, other, '同名群'].map((name) => ({
        name,
        selected: name === chat,
        duplicate: name === '同名群',
        unread: 0,
        preview: '离线消息',
        time: '11:30',
      })),
      messages: [repeated ? question : unrelated, question].map((text, i) => ({
        sender: i === 1 ? tailAuthor : '小禾',
        text,
        kind: 'text',
        time: '11:30',
        own: false,
      })),
    })
    const overview = {
      version: 'test',
      models: {
        active_id: 'mock',
        profiles: [{ id: 'mock', name: '模拟模型', model: 'offline', configured: true, active: true }],
      },
      rule: { mode: 'off', chat: '', trigger: '小助手', cooldown: 120, instruction: '' },
      monitor: { status: '已关闭', checked: '' },
      archive: {},
      deliveries: { items: [], hourly: Array(24).fill(0) },
    }
    const policy = {
      ok: true,
      mode: 'normal',
      mode_label: '正常',
      threshold: 38,
      agent_name: '交接小助理',
      aliases: ['小禾', '值班助手'],
      personality: '简洁回答交接问题。',
      agent_enabled: true,
      auto_reply_enabled: true,
      sender_enabled: false,
      paused: false,
      allowed: true,
      configured: true,
      use_global: false,
      enabled: true,
      style_enabled: true,
      send_delay_min_seconds: 1.2,
      send_delay_max_seconds: 3.5,
      poll_interval_seconds: 5,
      min_interval_seconds: 0,
      hourly_limit: 12,
      streak_limit: 3,
    }
    const fail = (route, reason) => {
      errors.push(reason)
      return route.abort('blockedbyclient')
    }
    const groups = [
      { username: 'a@chatroom', display_name: '离线演练甲群', is_group: true, message_count: 12 },
      { username: 'b@chatroom', display_name: '离线演练乙群', is_group: true, message_count: 32 },
    ]
    const member = {
      chat_username: 'a@chatroom',
      group_nickname: '小甲',
      member_username: 'local-test',
      alias: 'localtest',
    }
    const calls = []
    let useChats = true
    const settingsUpdates = []
    const guardChecks = []
    const purges = []
    let probes = 0
    let desktopPolicy = {
      auto_login: true,
      nightly_restart: true,
      delay_seconds: 3,
      start_time: '00:03',
      stop_time: '23:58',
    }
    let guard = {
      enabled: false,
      auto_click_relogin: true,
      check_interval_seconds: 60,
      stale_sync_minutes: 5,
      notify_enabled: false,
      notify_repeat_minutes: 10,
      recovery_notify_enabled: true,
      notify_token: 'fixture-only',
    }
    const updates = []
    const defaults = { min_interval_seconds: 0, hourly_limit: 0, streak_limit: 0 }
    const talk = {
      agent: { enabled: true, auto_reply_enabled: true, reply_mode: 'normal', personality: '保留人格' },
      talk_modes: Object.fromEntries(
        ['quiet', 'normal', 'active', 'wild'].map((mode, i) => [
          mode,
          { ...defaults, threshold: [65, 38, 24, 12][i] },
        ]),
      ),
      reply_sender: {
        ...defaults,
        enabled: false,
        mode: 'draft_only',
        maintenance_paused: false,
        allowed_chats: ['含，逗号的群'],
        excluded_members_by_chat: {},
        poll_interval_seconds: 5,
        send_delay_min_seconds: 1.25,
        send_delay_max_seconds: 5,
      },
      chat_reply_settings: {},
      llm_profiles: [{ id: 'mock', api_key: 'fixture-only' }],
    }

    // Closed allowlist, including redirects and popup requests. Never continue a route.
    await ctx.route('**/*', async (route) => {
      const req = route.request(),
        url = new URL(req.url()),
        key = req.method() + ' ' + url.pathname
      if (url.origin !== origin) return fail(route, 'Blocked non-test origin')
      const json = (value) => route.fulfill({ json: value })
      const name = url.pathname
      if (key === 'GET /api/chats') return json({ chats: useChats ? groups : [] })
      if (key === 'POST /api/login-guard/run-once') {
        guardChecks.push(req.postDataJSON())
        return json({ ok: true, state: { phase: 'waiting_mobile_confirm' } })
      }
      if (key === 'POST /api/maintenance/cleanup') {
        purges.push(req.postDataJSON())
        return json({
          ok: true,
          dry_run: false,
          deleted: {
            ingest_runs: 1,
            ai_index_runs: 2,
            ai_memory_extract_runs: 3,
            agent_skill_runs: 4,
            reply_outbox: 6,
          },
        })
      }
      if (key === 'GET /api/controller/status') {
        probes++
        return json({
          ok: true,
          backend: 'pelorus',
          controller: { available: true, login_window: probes === 1 },
        })
      }
      if (key === 'GET /api/suite-status') return json({ services: [] })
      if (key === 'GET /api/desktop-settings' || key === 'POST /api/desktop-settings') {
        if (req.method() === 'POST') {
          desktopPolicy = req.postDataJSON()
          settingsUpdates.push(desktopPolicy)
        }
        return json({
          settings: desktopPolicy,
          running: desktopPolicy.nightly_restart,
          timezone: 'Asia/Shanghai',
        })
      }
      if (key === 'POST /api/config') {
        const update = req.postDataJSON()
        if (update._save_source === 'talk') {
          updates.push(update)
          Object.assign(talk.agent, update.agent)
          for (const k of ['talk_modes', 'reply_sender', 'chat_reply_settings']) talk[k] = update[k]
          return json({ config: talk })
        }
        if (update._save_source !== 'login_guard') return fail(route, 'Unexpected settings update')
        settingsUpdates.push(update)
        guard = update.login_guard
        return json({ config: { login_guard: guard } })
      }
      if (key === 'GET /api/status-lite') return json({ config: { ...talk, login_guard: guard } })
      if (req.method() === 'GET' && name === '/api/reply/outbox')
        return json({
          outbox: [
            {
              outbox_id: '0123456789abcdef',
              created_at: '2026-05-01T10:00:00Z',
              chat_display_name: groups[0].display_name,
              status: 'failed',
              error: '模拟旧发送失败',
              mode: 'manual_send',
              reply_text: '模拟回复',
            },
          ],
        })
      if (req.method() === 'GET' && name === '/api/chat-members') return json({ members: [member] })
      if (req.method() === 'POST' && (name === '/api/preview-reply' || name === '/api/debug-talk'))
        return json({
          ok: true,
          chat: groups[0].username,
          text: '怎么交接？',
          reply: name.includes('preview') ? '明早九点交接。' : undefined,
          scoring: {
            score: 42,
            threshold: 38,
            decision: 'reply',
            mode_label: '正常',
            hits: [{ name: '群里提问', score: 30 }],
          },
        })
      if (
        req.method() === 'POST' &&
        ['/api/reply/draft', '/api/reply/send', '/api/reports/group-daily'].includes(name)
      ) {
        const payload = req.postDataJSON()
        calls.push({ name, payload })
        return json({ ok: true, sent: name === '/api/reply/send' || !!payload.send })
      }

      if (key === 'GET /v1/live') return json(snapshot())
      if (key === 'GET /v1/merge-queue') return json(mergeFeed)
      if (key === 'GET /v1/overview') return json(overview)
      if (key === 'GET /v1/rules')
        return json({
          rules: [...managed.values()],
          monitors: Object.fromEntries(
            [...managed.keys()].map((group) => [
              group,
              {
                ...(group === overview.rule.chat ? overview.monitor : { status: '等待新消息' }),
                source:
                  group === other
                    ? { ...source, enabled: managed.get(group).policy?.independent_source !== false }
                    : { ...source, connected: false },
              },
            ]),
          ),
        })
      if (key === 'GET /v1/policy') {
        if (![primary, other].includes(url.searchParams.get('chat')))
          return fail(route, 'Unexpected policy target')
        return json({ ...policy, ...managed.get(url.searchParams.get('chat'))?.policy })
      }
      if (key === 'GET /api/style-personas') {
        const chatId = url.searchParams.get('chat')
        if (chatId !== 'b@chatroom') return fail(route, 'Unexpected group persona query')
        return json({
          chat_username: chatId,
          top10: [
            { person_key: 'candidate', display_name: '风格甲', has_card: true },
            { person_key: 'none', display_name: '未训练', has_card: false },
          ],
        })
      }
      if (key === 'GET /v1/decisions') {
        decisionReads++
        if (url.searchParams.get('chat') === primary)
          return json({ items: [{ chat: other, time: '2026-06-15T02:00:01Z', message: '外群原话' }] })
        if (url.searchParams.get('chat') !== other) return fail(route, 'Unexpected decision target')
        return json({
          items: [
            {
              chat: other,
              seq: 125,
              time: '2026-06-15T02:10:32Z',
              decision: 'reply',
              lane: 'passive',
              session_state: 'engaged',
              session_reason: '同一人继续追问，沿用上一轮话题。',
              session_expires_at: '2026-06-15T02:20:32Z',
              session_ttl: 600,
              ...fixtureTask,
              source: 'semantic',
              semantic_candidate: true,
              semantic_reason: '同一成员又补充了需求，核对是否仍在向助手提问。',
              confidence: 0.94,
              merge_target_ms: 1800,
              merge_reason: '普通消息，短暂等待',
              sender: '小夏',
              parallel_count: 2,
              parallel_limit: 3,
              atmosphere: 'pair',
              atmosphere_messages: 11,
              atmosphere_speakers: 2,
              participation_pct: 18,
              atmosphere_reason: '两位群友正在交流，继续回应原提问者。',
              quote_target: '小夏',
              message_source: 'atspi',
              message: '还有第二张表',
              parts: ['那能用宏吗？', '还有第二张表'],
              merge_wait_ms: 1800,
              topic: 'same',
              addressee: 'assistant',
              cooldown_kind: 'passive',
              cooldown_remaining: 0,
              cooldown_seconds: 0,
              delivery: latestDelivery,
              reason: '对方补充了处理范围，适合连同上个问题一起答。',
            },
            {
              chat: other,
              // Two inbound messages can share a timestamp. Selecting one must not show the other's task.
              seq: 124,
              time: '2026-06-15T02:10:32Z',
              message_source: 'notifications',
              atmosphere: 'busy',
              decision: 'silent',
              lane: 'active',
              session_state: 'pending',
              session_reason: '刚有人向全群求助，等待补充。',
              sender: '小宁',
              message: '有人会处理表格吗？',
              session_expires_at: '2026-06-15T02:11:22Z',
              help_request: true,
              cooldown_kind: 'busy',
              cooldown_remaining: 27,
              cooldown_seconds: 108,
              limited: true,
              hits: [{name: '本群偏好的公开话题',score: 12}],
              delivery: 'skipped',
              reason: '群聊繁忙，延长主动回复间隔。',
            },
            {
              chat: other,
              time: '2026-06-15T02:03:15Z',
              sender: '小宁',
              quote_target: '小宁',
              message_source: 'desktop',
              decision: 'reply',
              lane: 'direct',
              session_state: 'started',
              cooldown_kind: 'direct',
              delivery: 'confirmed',
              greeting_fallback: true,
              direct_retries: 1,
              late_image: true,
              delivery_reason: '尚未提交，等待重新核验',
              reason: '明确提及当前账号。',
            },
            {
              chat: other,
              time: '2026-06-15T02:02:25Z',
              decision: 'reply',
              lane: 'active',
              session_state: 'closed',
              delivery: 'uncertain',
              reason: '未核对回显。',
            },
            {
              chat: other,
              decision: 'silent',
              source: 'ignore',
              lane: 'active',
              addressee: 'other',
              topic: 'new',
              time: '2026-06-15T02:00:00Z',
              reason: '已转向其他成员',
            },
            { chat: primary, decision: 'reply', reason: '外群记录' },
          ],
        })
      }
      if (key === 'POST /v1/simulate') {
        const input = req.postDataJSON()
        simulations.push(input)
        return json({
          ok: true,
          chat: input.chat,
          decision: 'reply',
          score: 42,
          threshold: input.policy.threshold,
          mode_label: '活跃',
          source: input.semantic ? 'semantic' : 'followup',
          confidence: input.semantic ? 0.91 : 0,
          lane: 'passive',
          topic: 'same',
          addressee: 'assistant',
          context_stage: 'recent',
          context_age: input.recent?.[0]?.age_seconds ?? 42,
          followup: true,
          ...(input.preview
            ? { preview_reply: '可以，用宏时先把表格另存一份。', send_delay_seconds: 1.8 }
            : {}),
          ...(input.recent?.length > 2
            ? {
                sender: input.sender,
                require_quote: true,
                parallel_count: 2,
                parallel_limit: input.policy.parallel_limit,
                atmosphere: 'normal',
                atmosphere_messages: 5,
                atmosphere_speakers: 2,
                participation_pct: 40,
              }
            : {}),
          ...(input.parts
            ? {
                parts: input.parts,
                merge_wait_ms: input.policy.merge_wait_ms || 1800,
                session_state: 'engaged',
                session_reason: '同一成员在会话内补充要求。',
                cooldown_kind: 'passive',
                cooldown_seconds: 0,
              }
            : {}),
          ...(input.recent?.[0]?.text === '帮我做一张活动分组表'
            ? {
                task_goal: '帮我做一张活动分组表',
                task_topic: '活动分组表',
                task_constraints: input.parts || [],
                session_ttl: 600,
                merge_wait_ms: 5000,
                merge_target_ms: 5000,
                merge_reason: '补充条件，等待说完',
                semantic_reason: input.parts ? '' : '核对对话意图',
                semantic_candidate: !input.parts,
              }
            : {}),
          ...(input.parts?.[0]?.startsWith('@')
            ? {
                lane: 'direct',
                cooldown_kind: 'direct',
                merge_wait_ms: 800,
                merge_target_ms: 800,
                merge_reason: '明确 @ 本人且已有正文，快速回应',
              }
            : {}),
          reason: '接续同一位群成员的追问',
          hits: [],
        })
      }
      if (key === 'POST /v1/stop-all') {
        stopped++
        for (const [name, r] of managed) managed.set(name, { ...r, mode: 'off' })
        overview.rule = managed.get(overview.rule.chat)
        return json({ ok: true })
      }
      if (key === 'POST /v1/remove-rule') {
        const group = req.postDataJSON().chat
        if (managed.get(group)?.mode !== 'off') return fail(route, 'Removing enabled group')
        removed.push(group)
        managed.delete(group)
        overview.rule = [...managed.values()][0] || {
          mode: 'off',
          strategy: 'persona',
          chat: '',
          trigger: '小助手',
          instruction: '',
          cooldown: 120,
        }
        return json({ ok: true })
      }
      if (key === 'POST /v1/rule') {
        const input = req.postDataJSON()
        rules.push(input)
        managed.set(input.rule.chat, input.rule)
        overview.rule = input.rule
        overview.monitor.status = input.rule.mode === 'off' ? '已关闭' : '正在监听'
        return json({ ok: true, rule: input.rule })
      }
      if (key === 'GET /v1/records')
        return json({
          items: [{ id: 1, chat: primary, kind: 'draft', text: archived, time: '2026-06-15T01:00:00Z' }],
        })
      if (key === 'POST /v1/open') {
        const selected = req.postDataJSON().chat
        if (![primary, other].includes(selected)) return fail(route, 'Unknown chat')
        chat = selected
        revision += '-open'
        return json(snapshot())
      }
      if (key === 'POST /v1/generate') {
        generations.push(req.postDataJSON())
        return json({ ok: true, model: 'offline', text: suggestion, elapsed_ms: 12 })
      }
      if (key === 'POST /v1/send') {
        sends.push(req.postDataJSON())
        return json(
          uncertain ? { ok: false, uncertain: true, error: '模拟回显超时' } : { ok: true, confirmed: true },
        )
      }
      if (
        req.method() === 'GET' &&
        /^\/(?:mark\.svg|assets\/[\w.-]+\.(?:js|css|svg|webp|png|woff2?))?$/.test(url.pathname)
      ) {
        const asset = path.join(root, url.pathname === '/' ? 'index.html' : url.pathname.slice(1))
        if (fs.existsSync(asset)) return route.fulfill({ path: asset })
      }
      return fail(route, 'Unhandled request ' + key)
    })
    if (ctx.routeWebSocket)
      await ctx.routeWebSocket('**/*', (socket) => {
        errors.push('Unexpected websocket')
        return socket.close()
      })
    const page = await ctx.newPage()
    // Optional local visual review. These screenshots contain only the
    // synthetic records served above. Nothing is written on a normal run.
    const shots = process.env.WECHAT_UI_PREVIEW_DIR
    async function capture(name, locator) {
      if (!shots) return
      fs.mkdirSync(shots, { recursive: true })
      await page.locator('.toast').first().waitFor({ state: 'hidden', timeout: 10000 })
      await locator.evaluate((el) => el.scrollIntoView({ block: 'center' }))
      await locator.screenshot({ path: path.join(shots, name + '.png'), animations: 'disabled' })
    }
    page.setDefaultTimeout(4500)
    page.on('pageerror', (e) => errors.push(e.message))
    const button = (name) => page.getByRole('button', { name, exact: true })
    const editor = page.getByLabel('消息草稿')
    const send = page.locator('#prepare-send')
    const modal = page.locator('dialog.confirm')
    const final = button('确认发送')
    const refresh = () => page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
    const waitDraft = (text) =>
      page.waitForFunction(
        (expected) => document.querySelector('textarea[aria-label="消息草稿"]')?.value === expected,
        text,
      )
    const waitChat = (name) => page.locator('.chat-head strong').filter({ hasText: name }).waitFor()
    await page.goto(origin + '/#inbox')
    await waitChat(primary)
    assert.ok(await page.locator('.session-row').filter({ hasText: '同名群' }).isDisabled())
    assert.ok(await send.isDisabled())

    await editor.fill('未完成内容')
    await editor.press('Enter')
    assert.equal(await editor.inputValue(), '未完成内容\n')
    await editor.fill('提醒交接时间')
    await page.locator('.msg').last().hover()
    await page.getByTitle('引用到 AI 草稿').last().click()
    await page.locator('.assist').click()
    await waitDraft(suggestion)
    assert.equal(generations.length, 1)
    assert.ok(generations[0].prompt.includes(question))
    assert.ok(generations[0].prompt.includes('提醒交接时间'))
    assert.ok(!JSON.stringify(generations).includes(unrelated))
    await editor.press('Control+Enter')
    await modal.waitFor()
    assert.ok((await modal.innerText()).includes(primary))
    assert.equal(await modal.locator('.confirm-body').innerText(), suggestion)
    await button('返回编辑').click()
    await modal.waitFor({ state: 'hidden' })
    assert.equal(await editor.inputValue(), suggestion)
    assert.equal(sends.length, 0)

    await send.click()
    await modal.waitFor()
    revision = 'r2'
    await refresh()
    await modal.getByText(/当前会话有变化/).waitFor()
    assert.ok(await final.isDisabled())
    await page.keyboard.press('Escape')
    await modal.waitFor({ state: 'hidden' })
    await send.click()
    await modal.waitFor()
    chat = other
    revision = 'r3'
    await refresh()
    await waitChat(other)
    await modal.waitFor({ state: 'hidden' })
    assert.equal(await editor.inputValue(), '')
    assert.equal(sends.length, 0)
    await page.locator('.session-row').filter({ hasText: primary }).click()
    await waitDraft(suggestion)
    await page.reload()
    await waitDraft(suggestion)
    assert.equal(sends.length, 0)
    console.log('PASS  AI 草稿、取消、会话变化保护、切群及刷新恢复')

    await send.click()
    await modal.waitFor()
    assert.equal(sends.length, 0)
    await final.click()
    await waitDraft('')
    assert.equal(sends.length, 1)
    const { request_id, ...confirmed } = sends[0]
    assert.deepEqual(confirmed, { chat: primary, text: suggestion, revision, confirmed: true })
    assert.match(request_id, /^[a-zA-Z0-9_-]{16,80}$/)

    await page.goto(origin + '/#history')
    await button('恢复为草稿').click()
    await waitDraft(archived)
    await page.goto(origin + '/#history')
    await button('恢复为草稿').click()
    await page.getByText(/原群有未完成的草稿/).waitFor()
    await page.goto(origin + '/#inbox')
    await waitDraft(archived)
    assert.equal(sends.length, 1)
    console.log('PASS  明确确认后仅模拟提交一次、归档恢复和覆盖保护')

    desktopDraft = true
    await refresh()
    await page.getByText(/微信输入框已有草稿/).waitFor()
    assert.ok(await send.isDisabled())
    desktopDraft = false
    await refresh()
    await page.getByText(/微信输入框已有草稿/).waitFor({ state: 'hidden' })
    for (const width of [390, 360]) {
      await page.setViewportSize({ width, height: 840 })
      await editor.waitFor()
      const fits = await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)
      assert.ok(fits, 'Horizontal overflow at ' + width)
      const box = await send.boundingBox()
      assert.ok(box && box.x >= 0 && box.x + box.width <= width && box.y + box.height <= 840)
      await button('会话列表').click()
      await page.getByLabel('搜索会话', { exact: true }).fill(primary)
      await page.locator('.session-row').filter({ hasText: primary }).click()
      await editor.waitFor()
      assert.equal(await editor.inputValue(), archived)
    }
    const nativeReply = button('微信引用回复')
    assert.equal(await nativeReply.count(), 1)
    await nativeReply.click()
    await page
      .locator('.quoted')
      .getByText(/微信引用 · 小禾/)
      .waitFor()
    await send.click()
    await modal.locator('.confirm-quote').getByText(question).waitFor()
    // The body and revision can remain equal after a sender correction.
    tailAuthor = '小宁'
    await refresh()
    await modal.getByText(/当前会话有变化/).waitFor()
    assert.ok(await final.isDisabled())
    await button('返回编辑').click()
    assert.ok(await send.isDisabled())
    await nativeReply.click()
    await page.reload()
    await waitDraft(archived)
    if (!(await editor.isVisible())) await page.locator('.session-row').filter({ hasText: primary }).click()
    await page.getByText(/原消息需重新核对/).waitFor()
    assert.ok(await send.isDisabled())
    await nativeReply.click()
    await send.click()
    await modal
      .locator('.confirm-quote')
      .getByText(/微信引用 · 小宁/)
      .waitFor()
    chat = other
    await refresh()
    await waitChat(other)
    await modal.waitFor({ state: 'hidden' })
    assert.equal(await editor.inputValue(), '')
    assert.equal(await page.locator('.quoted').count(), 0)
    chat = primary
    repeated = true
    await refresh()
    await waitChat(primary)
    assert.ok(await send.isDisabled())
    assert.equal(await nativeReply.count(), 0)
    repeated = false
    tailAuthor = '小禾'
    await refresh()
    await nativeReply.click()
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    assert.equal(sends.length, 1)
    uncertain = true
    await send.click()
    await final.click()
    await button('已核对并清空草稿').waitFor()
    assert.ok(await send.isDisabled())
    assert.equal(await editor.inputValue(), archived)
    await editor.press('Control+Enter')
    assert.ok(!(await modal.isVisible()))
    assert.equal(sends.length, 2)
    assert.deepEqual(sends[1].quote, { sender: '小禾', text: question })
    assert.equal(sends[1].text, archived)
    assert.equal(sends[1].chat, primary)
    console.log('PASS  微信引用绑定群、作者和末条正文，切群、重复原文、作者变化和刷新后无法降级发送。')
    assert.notEqual(sends[0].request_id, sends[1].request_id)
    console.log('PASS  手机布局、已有草稿保护、回显不明时禁止重发')

    await page.goto(origin + '/#automation')
    await button('仅生成草稿').click()
    await button('使用当前群').click()
    const skip = page.getByRole('checkbox', { name: '无需触发词', exact: true })
    const trigger = page.getByLabel('触发词', { exact: true })
    const save = button('保存规则')
    const warning = page.locator('.au-trigger-option p')
    const state = page.locator('.au-state')
    assert.equal(await trigger.inputValue(), '小助手')
    assert.ok(!(await skip.isChecked()))
    for (const value of ['', ' ', '助', ' 交接助手']) {
      await trigger.fill(value)
      assert.ok(await save.isDisabled())
      assert.ok(!(await skip.isChecked()))
    }
    await trigger.fill('交接助手')
    await skip.check()
    assert.ok(await trigger.isDisabled())
    assert.equal(await trigger.inputValue(), '')
    assert.match(await warning.innerText(), /其他成员的单行文字.*冷却期.*跳过/)
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    await skip.uncheck()
    assert.equal(await trigger.inputValue(), '交接助手')
    await skip.check()
    await save.click()
    await state.getByText(/仅生成草稿.*无需触发词/).waitFor()
    assert.equal(rules.length, 1)
    assert.equal(rules[0].rule.trigger, '')
    assert.equal(rules[0].rule.chat, primary)
    assert.equal(rules[0].rule.mode, 'draft')
    assert.equal(rules[0].rule.strategy, 'simple')
    assert.equal(rules[0].confirm_chat, undefined)
    await page.reload()
    await warning.waitFor()
    assert.ok(await skip.isChecked())
    await skip.uncheck()
    assert.equal(await trigger.inputValue(), '小助手')
    await trigger.fill('')
    assert.ok(await save.isDisabled())
    await button('取消编辑').click()
    assert.ok(await skip.isChecked())
    await button('自动发送').click()
    await button('核对并开启').click()
    await page.locator('dialog .au-caution').waitFor()
    const confirmGroup = page.getByLabel('请输入完整群名')
    const enable = button('确认开启自动发送')
    assert.ok(await enable.isDisabled())
    await confirmGroup.fill(primary + ' ')
    assert.ok(await enable.isDisabled())
    assert.equal(rules.length, 1)
    await confirmGroup.fill(primary)
    await enable.click()
    await state.getByText(/自动发送.*无需触发词/).waitFor()
    assert.deepEqual(rules[1], { rule: { ...rules[0].rule, mode: 'auto' }, confirm_chat: primary })
    await button('立即停止').click()
    await state.getByText('接话已关闭').waitFor()
    assert.deepEqual(rules[2], { rule: { ...rules[0].rule, mode: 'off' } })
    console.log('PASS  兼容旧规则、触发词校验、无需触发词显式选择与恢复、群名复核和急停')

    // A partial simple-rule edit must neither block a persona rule nor widen
    // the scope of the original simple rule if the user switches back later.
    overview.rule = { ...overview.rule, trigger: '交接助手' }
    managed.set(primary, overview.rule)
    overview.monitor.last_decision = {
      chat: primary,
      time: '2026-06-15T01:01:00Z',
      decision: 'silent',
      reason: 'score_below_threshold',
      score: 22,
      threshold: 38,
      mode_label: '正常',
      hits: [
        { name: '群内提问', score: 30 },
        { name: '上次无人回应', score: -8 },
      ],
    }
    await page.reload()
    await trigger.waitFor()
    await button('仅生成草稿').click()
    await trigger.fill('')
    await page.getByLabel('冷却时间（秒）').fill('')
    assert.ok(await save.isDisabled())
    await button('人格与评分').click()
    const details = page.locator('.au-policy')
    const decision = page.locator('#au-view-settings .au-decision')
    async function showSettings() {
      await button('群设置').click()
      const active = page.locator('#au-view-settings .ad-details')
      if (!(await active.evaluate((el) => el.open))) await active.locator('summary').first().click()
    }
    async function intent(name) {
      await button('群设置').click()
      const summary = page.locator('.au-custom summary').filter({ hasText: name })
      if (!(await summary.evaluate((el) => el.parentElement.open))) await summary.click()
    }
    const pace = () => intent('会话、合并与语气')
    const criteria = () => intent('评分与语义判断')
    const follow = () => intent('连续对话与时间衰减')
    const simulate = () => button('接话模拟').click()
    const overviewPage = () => button('概览').click()
    const historyPage = () => button('记录与草稿').click()
    await showSettings()
    const selfName = page.getByLabel('我在本群的昵称', { exact: true })
    await details.getByText(policy.personality).waitFor()
    assert.equal(await selfName.inputValue(), '')
    assert.match(await page.locator('#au-self-help').innerText(), /单独提到昵称不算点名.*留空也可启用/)
    assert.doesNotMatch(await page.locator('.au-self-name').innerText(), /已自动识别/)
    assert.equal(await trigger.count(), 0)
    assert.equal(await skip.count(), 0)
    assert.equal(await page.getByLabel('冷却时间（秒）').count(), 0)
    assert.equal(await page.getByLabel('回复要求').count(), 0)
    const detailsText = await details.innerText()
    for (const item of [
      '交接小助理',
      '单群评分策略',
      '小禾、值班助手',
      '正常 · 38 分',
      '提及或评分达标',
      '1.2–3.5 秒',
      '5 秒',
      '12 次',
      '3 次',
    ]) {
      assert.ok(detailsText.includes(item), 'Missing policy detail ' + item)
    }
    assert.ok(!detailsText.includes('最小回复间隔'))
    assert.equal(await details.getByText('人格设置').getAttribute('href'), '#persona')
    assert.equal(await details.getByText('接话策略').getAttribute('href'), '#talk')
    assert.equal(await page.locator('.au-root a[href*="classic"]').count(), 0)
    assert.match(await decision.innerText(), /得分 22 \/ 门槛 38[\s\S]*评分未达门槛[\s\S]*\+30[\s\S]*-8/)
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    await save.click()
    await state.getByText(/仅生成草稿.*人格与评分/).waitFor()
    assert.deepEqual(rules[3], {
      rule: { ...rules[0].rule, trigger: '交接助手', strategy: 'persona' },
    })
    assert.equal(rules[3].rule.self_name, '')
    await page.reload()
    await showSettings()
    await details.getByText(policy.personality).waitFor()
    assert.equal(await button('人格与评分').getAttribute('aria-pressed'), 'true')
    await button('自动发送').click()
    const verify = button('核对并开启')
    await verify.click()
    assert.ok(await enable.isDisabled())
    assert.match(await page.locator('.au-summary').innerText(), /门槛 38 分/)
    assert.doesNotMatch(await page.locator('.au-summary').innerText(), /冷却/)
    await confirmGroup.fill(primary)
    policy.paused = true
    await refresh()
    await details.getByText(/接话已暂停/).waitFor()
    await page.locator('dialog.au-dialog').waitFor({ state: 'hidden' })
    assert.ok(await verify.isDisabled())
    assert.equal(rules.length, 4)
    policy.paused = false
    policy.allowed = false
    await refresh()
    await details.getByText(/此群不在允许范围内/).waitFor()
    assert.ok(await verify.isDisabled())
    policy.allowed = true
    policy.enabled = false
    policy.use_global = true
    policy.min_interval_seconds = 10
    overview.monitor.last_decision = { ...overview.monitor.last_decision, chat: other }
    await refresh()
    await details.getByText('仅被提及时').waitFor()
    await details.getByText('沿用全局评分').waitFor()
    await details.getByText('10 秒').waitFor()
    await decision.getByText('这个群暂无判定记录').waitFor()
    policy.auto_reply_enabled = false
    policy.enabled = true
    overview.monitor.last_decision = {
      ...overview.monitor.last_decision,
      chat: primary,
      score: null,
      reason: '已达到本群每小时回复上限',
      hits: [],
    }
    await refresh()
    await decision.getByText(/未评分/).waitFor()
    await details.getByText('仅被提及时').waitFor()
    await verify.click()
    assert.equal(await confirmGroup.inputValue(), '')
    await confirmGroup.fill(primary)
    await enable.click()
    await state.getByText(/自动发送.*人格与评分/).waitFor()
    assert.deepEqual(rules[4], { rule: { ...rules[3].rule, mode: 'auto' }, confirm_chat: primary })
    policy.sender_enabled = true
    await refresh()
    await details.getByText(/请先在「接话策略」中关闭/).waitFor()
    await button('立即停止').click()
    await state.getByText('接话已关闭').waitFor()
    assert.deepEqual(rules[5], { rule: { ...rules[3].rule, mode: 'off' } })
    console.log('PASS  人格与评分、历史判定、频控、策略变更保护和急停')

    policy.sender_enabled = false
    await refresh()
    await details.getByText(/请先在「接话策略」中关闭/).waitFor({ state: 'hidden' })
    assert.ok(await save.isDisabled())
    for (const invalid of [
      '@阿禾',
      '阿＠禾',
      '阿\n禾',
      ' 阿禾',
      '阿禾 ',
      '所有人',
      '全体成员',
      '禾'.repeat(65),
    ]) {
      await selfName.fill(invalid)
      assert.ok(await page.locator('#au-self-error').isVisible())
      assert.ok(await save.isDisabled())
    }
    await selfName.fill('禾'.repeat(64))
    assert.ok(await save.isEnabled())
    const nickname = '阿禾 🌿'
    await selfName.fill(nickname)
    await button('仅生成草稿').click()
    await save.click()
    await state.getByText(/仅生成草稿.*人格与评分/).waitFor()
    assert.deepEqual(rules[6], { rule: { ...rules[3].rule, self_name: nickname } })
    await page.reload()
    await showSettings()
    await details.getByText(policy.personality).waitFor()
    assert.equal(await selfName.inputValue(), nickname)
    assert.ok(await save.isDisabled())
    await selfName.fill('')
    assert.ok(await save.isEnabled())
    await button('取消编辑').click()
    assert.equal(await selfName.inputValue(), nickname)
    await button('自动发送').click()
    await verify.click()
    await page
      .locator('dialog .au-summary')
      .getByText('匹配 @' + nickname)
      .waitFor()
    await button('返回修改').click()
    await button('取消编辑').click()
    chat = other
    await refresh()
    await button('使用当前群').click()
    await showSettings()
    await details.getByText(policy.personality).waitFor()
    assert.equal(await selfName.inputValue(), '')
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    await button('取消编辑').click()
    assert.equal(await selfName.inputValue(), nickname)
    await button('简单规则').click()
    assert.equal(await selfName.count(), 0)
    page.once('dialog', (d) => d.accept())
    await button('使用当前群').click()
    await button('人格与评分').click()
    await showSettings()
    await details.getByText(policy.personality).waitFor()
    assert.equal(await selfName.inputValue(), '')
    await button('仅生成草稿').click()
    await save.click()
    await state.getByText(new RegExp(other)).waitFor()
    assert.deepEqual(rules[7], { rule: { ...rules[3].rule, chat: other, self_name: '', trigger: '小助手' } })
    console.log('PASS  群昵称选填、校验、保存和跨群隔离')

    const field = (name) => page.getByLabel(name, { exact: true })
    await page.locator('.au-list').getByText('2 / 2 已启用').waitFor()
    assert.equal(await page.locator('.au-roster button').count(), 2)
    assert.equal(await button('删除规则').count(), 0)
    await criteria()
    await field('活跃度').selectOption('active')
    await field('评分门槛').fill('101')
    assert.ok(await save.isDisabled())
    await field('评分门槛').fill('31')
    await intent('本群人格与说话风格')
    await field('本群人格补充').fill('先给结论')
    await criteria()
    await field('语义判断').selectOption('true')
    await field('语义判断下限').fill('25')
    await field('语义判断上限').fill('15')
    assert.ok(await save.isDisabled())
    await field('语义判断上限').fill('65')
    await field('最低语义置信度（%）').fill('86')
    await follow()
    await field('连续对话').check()
    assert.equal(await field('连续对话时长（秒）').inputValue(), '180')
    await field('连续对话时长（秒）').fill('3601')
    assert.ok(await save.isDisabled())
    await field('连续对话时长（秒）').fill('180')
    await intent('回复频率与发送延时')
    await field('最小回复间隔（秒）').fill('0')
    await field('每小时回复上限').fill('20')
    await field('连续回复上限').fill('4')
    await field('最短发送延时（秒）').fill('1.1')
    await field('最长发送延时（秒）').fill('0.8')
    assert.ok(await save.isDisabled())
    await field('最长发送延时（秒）').fill('4.6')
    assert.ok(await save.isEnabled())
    const personal = {
      mode: 'active',
      threshold: 31,
      instruction: '先给结论',
      semantic: true,
      semantic_low: 25,
      semantic_high: 65,
      semantic_confidence_pct: 86,
      followup_seconds: 180,
      min_interval_seconds: 0,
      hourly_limit: 20,
      streak_limit: 4,
      send_delay_min_seconds: 1.1,
      send_delay_max_seconds: 4.6,
    }
    await simulate()
    await field('模拟发言人').fill('小风')
    await field('模拟消息').fill('接下来呢？')
    await field('允许本次调用模型做语义判断').check()
    await field('带入本群最近对话，模拟连续追问').check()
    await button('模拟判定').click()
    await page.locator('.au-result').getByText('置信度 91%').waitFor()
    await page.locator('.au-result').getByText('连续对话').waitFor()
    assert.deepEqual(simulations, [
      {
        chat: other,
        sender: '小风',
        text: '接下来呢？',
        self_name: '',
        policy: personal,
        semantic: true,
        use_recent: true,
      },
    ])
    assert.equal(rules.length, 8)
    assert.equal(sends.length, 2)
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    await save.click()
    await showSettings()
    await details.getByText('本群补充 · 先给结论').waitFor()
    assert.deepEqual(rules[8], { rule: { ...rules[7].rule, policy: personal } })
    const runtime = {
      window_monitor: false, trace_enabled: true, image_capture_retries: 0, image_merge_ms: 2500,
      image_question_wait_ms: 2000, image_late_seconds: 9, direct_retry_seconds: 70, direct_retry_limit: 0,
      quote_image: false, quote_direct: true, feed_dedup_seconds: 18, natural_chat: false,
      topic_interest: '', interest_bonus: 4, quiet_minutes: 30, quiet_bonus: 0, answered_penalty: 18,
      topic_mode: 'auto', topic_gap_minutes: 12, topic_hourly_limit: 3, topic_repeat_minutes: 40,
      topic_window_seconds: 540, topic_confidence_pct: 81, topic_pair_enabled: false,
      topic_text_enabled: false, topic_image_enabled: true, topic_article_enabled: false, topic_folded_enabled: false,
      topic_dynamic_enabled: false, topic_floor_pct: 58, topic_ceiling_pct: 89, topic_activity_pct: 0,
      topic_interest_weight: 0, topic_learn_enabled: false, topic_profile_days: 10, topic_learn_min: 5, topic_preview_enabled: false,
      room_isolation: false, room_recovery_seconds: 15, recovery_pages: 1,
      continuity_guard: false, continuity_seconds: 60, semantic_followup: false, casual_brevity: false,
      vision_fast: false, vision_fast_tokens: 48, vision_priority: false, vision_wait_seconds: 31,
      vision_slow_seconds: 16, missed_alerts: false, reply_alert_seconds: 24,
      recall_retries: 0, recall_retry_ms: 30, image_context_limit: 4,
    }
    managed.set(other, { ...managed.get(other), policy: { ...personal, ...runtime } })
    await page.reload()
    await showSettings()
    await details.getByText('本群补充 · 先给结论').waitFor()
    assert.equal(await field('活跃度').inputValue(), 'active')
    assert.equal(await field('连续对话时长（秒）').inputValue(), '180')
    await button('恢复继承').click()
    assert.ok(await button('恢复继承').isDisabled())
    assert.equal(await field('活跃度').inputValue(), '')
    assert.equal(await field('会话保留时长（秒）').inputValue(), '')
    await simulate()
    assert.ok(await button('明确 @ 我').isDisabled())
    await showSettings()
    assert.equal(await field('语义判断').inputValue(), 'inherit')
    assert.ok(!(await field('连续对话').isChecked()))
    await button('取消编辑').click()
    await follow()
    await field('连续对话').uncheck()
    await criteria()
    await field('语义判断').selectOption('false')
    await save.click()
    await details.getByText('180 秒').waitFor({ state: 'hidden' })
    assert.deepEqual(rules[9].rule.policy, { ...runtime, ...personal, followup_seconds: 0, semantic: false })
    await follow()
    await field('连续对话').check()
    await field('连续对话时长（秒）').fill('120')
    await field('对话对象判断').selectOption('true')
    await field('话题关联判断').selectOption('false')
    await follow()
    await field('时间衰减').selectOption('true')
    await field('强关联截止（秒）').fill('120')
    assert.ok(await save.isDisabled())
    await field('强关联截止（秒）').fill('42')
    await field('近期话题截止（秒）').fill('90')
    await field('弱关联截止（秒）').fill('300')
    await field('重置话题（秒）').fill('901')
    assert.ok(await page.locator('.au-decay').isVisible())
    await page.getByText('回复频率与发送延时', { exact: true }).click()
    await button('填入建议限额').click()
    assert.equal(await field('最小回复间隔（秒）').inputValue(), '60')
    assert.equal(await field('被动回复间隔（秒）').inputValue(), '0')
    await field('被动每小时上限').fill('1001')
    assert.ok(await save.isDisabled())
    await field('被动每小时上限').fill('99')
    await field('被动连续回复上限').fill('5')
    await field('按字数调整发送延时').selectOption('true')
    await field('每字输入时间（毫秒）').fill('90')
    await page.getByText('本群人格与说话风格', { exact: true }).click()
    await field('绑定本群人格卡').selectOption('candidate')
    assert.equal(await field('绑定本群人格卡').locator('option').count(), 2)
    await field('本群完整人格').fill('熟悉大家的记录员')
    await field('回复长度偏好').selectOption('short')
    await field('主动反问概率').fill('101')
    assert.ok(await save.isDisabled())
    await field('主动反问概率').fill('0')
    await field('表情符号概率').fill('25')
    await field('幽默程度').fill('35')
    await field('口语化程度').fill('92')
    await field('延续话题概率').fill('12')
    await field('简短回复概率').fill('72')
    await page.getByText('成员熟悉程度', { exact: true }).click()
    await field('默认熟悉程度').fill('48')
    await field('成员昵称').fill('小张')
    await field('熟悉程度（%）').fill('100')
    await button('添加').click()
    await field('成员昵称').fill('小张')
    assert.ok(await button('添加').isDisabled())
    await field('成员昵称').fill('小林')
    await field('熟悉程度（%）').fill('0')
    await button('添加').click()
    await field('小张的熟悉程度').fill('')
    assert.ok(await save.isDisabled())
    await field('小张的熟悉程度').fill('75')
    await simulate()
    await field('自定义上轮对话').check()
    await field('模拟发言人').fill('小张')
    await field('模拟消息').fill('那能用宏吗？')
    await field('上轮消息').fill('两列怎么合并？')
    await field('助手上次回复').fill('用公式')
    await field('距上次回复（秒）').fill('86401')
    assert.ok(await button('模拟判定').isDisabled())
    await field('距上次回复（秒）').fill('86400')
    assert.ok(await button('模拟判定').isEnabled())
    await field('距上次回复（秒）').fill('42')
    await button('模拟判定').click()
    const sampleResult = page.locator('.au-result')
    await sampleResult.getByText('被动回复').waitFor()
    assert.match(await sampleResult.innerText(), /问助手/)
    assert.match(await sampleResult.innerText(), /延续话题/)
    assert.match(await sampleResult.innerText(), /距上轮 42 秒/)
    assert.deepEqual(simulations[1].recent, [
      { sender: '小张', text: '两列怎么合并？', age_seconds: 42, is_self_message: false },
      { sender: '', text: '用公式', age_seconds: 42, is_self_message: true },
    ])
    assert.equal(simulations[1].semantic, false)
    assert.equal(simulations[1].use_recent, undefined)
    assert.equal(simulations[1].preview, undefined)
    const prePreview = [sends.length, rules.length]
    await field('建议回复时调用当前模型预览措辞').check()
    await button('模拟判定').click()
    const preview = sampleResult.locator('.au-preview')
    await preview.getByText('可以，用宏时先把表格另存一份。').waitFor()
    assert.match(await preview.innerText(), /未发送.*预计等待 1.8 秒/)
    assert.deepEqual(simulations[2], { ...simulations[1], preview: true })
    assert.deepEqual([sends.length, rules.length], prePreview)
    await field('建议回复时调用当前模型预览措辞').uncheck()
    await preview.waitFor({ state: 'hidden' })
    await historyPage()
    await page.getByText('本群判定记录', { exact: true }).click()
    await page.locator('.au-history').getByText('问其他成员').waitFor()
    assert.doesNotMatch(await page.locator('.au-history').innerText(), /外群记录/)
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    const originalViewport = page.viewportSize()
    for (const width of [320, 390, 768, 1024, 1180, 1456]) {
      await page.setViewportSize({ width, height: 900 })
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
        'Expanded group settings overflow at ' + width,
      )
    }
    await page.setViewportSize(originalViewport)
    assert.equal(rules.length, 10)
    await save.click()
    await showSettings()
    await details.getByText('熟悉大家的记录员').waitFor()
    const advancedPolicy = {
      ...runtime,
      ...personal,
      semantic: false,
      followup_seconds: 120,
      address_check: true,
      topic_check: false,
      time_decay: true,
      decay_strong_seconds: 42,
      decay_recent_seconds: 90,
      decay_weak_seconds: 300,
      decay_reset_seconds: 901,
      min_interval_seconds: 60,
      hourly_limit: 10,
      streak_limit: 2,
      passive_min_interval_seconds: 0,
      passive_hourly_limit: 99,
      passive_streak_limit: 5,
      dynamic_delay: true,
      typing_ms_per_char: 90,
      persona_id: 'candidate',
      persona_text: '熟悉大家的记录员',
      reply_length: 'short',
      ask_back_pct: 0,
      emoji_pct: 25,
      humor_pct: 35,
      casual_pct: 92,
      continue_pct: 12,
      brief_pct: 72,
      familiarity: 48,
      member_familiarity: { 小张: 75, 小林: 0 },
    }
    assert.deepEqual(rules[10].rule.policy, advancedPolicy)
    assert.deepEqual(simulations[1].policy, advancedPolicy)
    await page.clock.setFixedTime(new Date('2026-06-15T02:11:02Z'))
    mergeFeed.items = [foreign]
    await page.reload()
    await showSettings()
    await details.getByText('熟悉大家的记录员').waitFor()
    assert.equal(await field('话题关联判断').inputValue(), 'false')
    await page.getByText('成员熟悉程度', { exact: true }).click()
    assert.equal(await field('小林的熟悉程度').inputValue(), '0')
    await button('移除成员 小林').click()
    assert.equal(await field('小林的熟悉程度').count(), 0)
    await button('取消编辑').click()
    console.log('PASS  本群人格、个别成员熟悉度、时间衰减、双重频控、模拟问答和判定历史。')
    await overviewPage()
    const panel = page.getByRole('region', { name: '本群会话' })
    const pathView = panel.getByRole('group', { name: '本轮回复路径' })
    await pathView.getByText('合并 2 条', { exact: true }).waitFor()
    await pathView.getByText('等了 1.8 秒').waitFor()
    assert.doesNotMatch(await panel.innerText(), /还有第二张表|外群记录/)
    assert.match(await panel.innerText(), /10:10:32/)
    assert.doesNotMatch(await panel.innerText(), /外群排队|保留各表表头|月度汇总表/)
    assert.equal(await field('连续对话时长（秒）').inputValue(), '120')
    await pathView.getByText('任务剩余 9 分 30 秒').waitFor()
    assert.equal(await pathView.getByRole('meter', { name: '语义置信度' }).getAttribute('value'), '94')
    await pathView.getByText('普通消息，短暂等待 · 目标 1.8 秒').waitFor()
    const groupTurn = pathView.getByRole('region', { name: '本轮群聊情况' })
    assert.match(await groupTurn.innerText(), /跟进 2 \/ 3 人/)
    await groupTurn.getByText('两人交谈').waitFor()
    await groupTurn.getByText('来源 · 独立会话采集').waitFor()
    await groupTurn.getByText('引用目标 · 小夏').waitFor()
    assert.doesNotMatch(await groupTurn.innerText(), /已引用/)
    assert.equal(await groupTurn.getByRole('meter', { name: '本轮我的发言占比' }).getAttribute('value'), '18')
    await panel.getByText('查看原话 · 2 条').click()
    await panel.getByText('还有第二张表').waitFor()
    const rounds = panel.locator('.as-timeline button[aria-pressed]')
    assert.equal(await rounds.count(), 5)
    await rounds.nth(1).click()
    await pathView.getByText('判定时还需等待 27 秒').waitFor()
    await panel.getByText('本轮评分明细 · 1 项').click()
    await panel.getByText('本群偏好的公开话题').waitFor()
    await panel.getByText('+12 分').waitFor()
    await groupTurn.getByText('来源 · 系统通知').waitFor()
    assert.doesNotMatch(await groupTurn.innerText(), /小夏|引用目标|两人交谈/)
    assert.equal(await panel.locator('.al-task').count(), 0)
    await pathView.getByText(/当轮时限至/).waitFor()
    assert.equal(await pathView.getByRole('timer').count(), 0)
    assert.match(await pathView.innerText(), /群聊繁忙/)
    assert.doesNotMatch(await panel.innerText(), /还有第二张表/)
    await rounds.nth(2).click()
    await pathView.getByText('免冷却').waitFor()
    await pathView.getByText(/明确 @ 本人优先/).waitFor()
    await pathView.getByText('模型未及时回复，已用简短招呼').waitFor()
    await pathView.getByText('投递前安排重试 1 次').waitFor()
    await pathView.getByText('已核对同一群友补发的图片，重新生成回复').waitFor()
    assert.equal(await panel.getByText('本群偏好的公开话题').count(), 0)
    assert.doesNotMatch(await pathView.innerText(), /尚未提交，等待重新核验/)
    await pathView.getByText('已确认发送').waitFor()
    await groupTurn.getByText('已引用 · 小宁').waitFor()
    await rounds.nth(3).click()
    await pathView.getByText('需核对微信').waitFor()
    await rounds.nth(4).click()
    await pathView.getByText('未记录投递').waitFor()
    await button('回到最新').click()
    await pathView.getByText('已生成草稿').waitFor()
    await panel.getByText('本轮任务').click()
    await panel.getByText('保留各表表头').waitFor()
    await panel.getByText(fixtureTask.task_goal).waitFor()
    const idleReads = decisionReads
    mergeFeed.items = [foreign, queueItem]
    await refresh()
    const queue = panel.getByRole('group', { name: '本群正在合并' })
    await queue.getByText('正在合并 3 条').waitFor()
    await queue.getByText('还等 3.3 秒').waitFor()
    assert.doesNotMatch(await panel.innerText(), /外群排队/)
    const viewportBeforeRhythm = page.viewportSize()
    for (const [width, name] of [
      [1456, 'session-desktop'],
      [390, 'session-phone'],
    ]) {
      await page.setViewportSize({ width, height: 1980 })
      await capture(name, panel)
      await capture(name + '-desk', page.locator('.au-root'))
    }
    await page.clock.setFixedTime(new Date('2026-06-15T02:21:00Z'))
    await pathView.getByText('任务已过期').waitFor()
    await queue.getByText('等待核对').waitFor()
    mergeFeed.items = [foreign]
    await refresh()
    await queue.waitFor({ state: 'hidden' })
    assert.equal(idleReads, decisionReads)
    await page.clock.setFixedTime(new Date())
    // Idle monitor polls don't fetch a second copy of all 60 decisions.
    const changeDelivery = async (delivery) => {
      latestDelivery = delivery
      mergeFeed.versions[other] = '2026-06-15T02:10:32Z|' + delivery + '|reply'
      overview.monitor.last_decision = {
        ...overview.monitor.last_decision,
        chat: other,
        time: '2026-06-15T02:10:32Z',
        delivery,
      }
      await refresh()
    }
    // The fast feed updates a delivery even without a full overview refresh.
    latestDelivery = 'pending'
    mergeFeed.versions[other] = '2026-06-15T02:10:32Z|pending|reply'
    await pathView.getByText('待确认', { exact: true }).waitFor()
    await panel.getByText('按日期排列').waitFor()
    const readsBeforeIdle = decisionReads
    overview.monitor.status = '已完成新一轮桌面检查'
    overview.monitor.checked = '2026-06-15T02:10:38Z'
    await refresh()
    await state.getByText(overview.monitor.status).waitFor()
    await changeDelivery('failed')
    await groupTurn.getByText(/引用回复未完成.*不会改发普通消息/).waitFor()
    assert.doesNotMatch(await groupTurn.innerText(), /已引用/)
    await changeDelivery('draft')
    await pathView.getByText('已生成草稿', { exact: true }).waitFor()
    assert.equal(decisionReads, readsBeforeIdle + 2)
    await historyPage()
    await page.getByText('本群判定记录', { exact: true }).click()
    await Promise.all([
      page.waitForResponse((response) => response.url().includes('/v1/decisions?')),
      button('刷新会话记录').click(),
    ])
    assert.equal(decisionReads, readsBeforeIdle + 3)
    await page.getByText('本群判定记录', { exact: true }).click()
    await page.setViewportSize({ width: 1456, height: 2250 })
    await overviewPage()
    await button('多人接话').click()
    const people = page.locator('#au-people')
    const sourceStatus = people.getByRole('group', { name: '本群消息来源状态' })
    await sourceStatus.getByText('已连接 · 系统通知、独立会话采集').waitFor()
    assert.match(await sourceStatus.innerText(), /去重后 24 个事件 · 匹配正文 19 条.*10:10/)
    assert.equal(await field('同时跟进人数滑块').inputValue(), '3')
    assert.equal(await field('微信引用方式').inputValue(), 'auto')
    assert.equal(await field('我的发言占比上限滑块').inputValue(), '25')
    await field('同时跟进人数（人）').fill('13')
    assert.ok(await save.isDisabled())
    await field('同时跟进人数（人）').fill('4')
    await field('微信引用方式').selectOption('off')
    await people.getByText(/安全紧跟/).waitFor()
    await field('微信引用方式').selectOption('always')
    await field('观察时长（秒）').fill('29')
    assert.ok(await save.isDisabled())
    await field('观察时长（秒）').fill('180')
    await field('活跃门槛（条）').fill('14')
    await field('我的发言占比上限（%）').fill('4')
    assert.ok(await save.isDisabled())
    await field('我的发言占比上限（%）').fill('20')
    for (const width of [320, 390, 768, 1024, 1456]) {
      await page.setViewportSize({ width, height: 1640 })
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
        'group controls overflow at ' + width,
      )
      if (width === 390 || width === 1456) await capture('people-' + width, people)
    }
    await field('判断群聊氛围和参与度').uncheck()
    assert.equal(await field('活跃门槛（条）').count(), 0)
    await field('判断群聊氛围和参与度').check()
    assert.equal(await field('活跃门槛（条）').inputValue(), '14')
    await field('启用独立消息源辅助采集').uncheck()
    await overviewPage()
    console.log('PASS  同秒多人判定互不串话、区分待引用与已引用、氛围和消息来源。')
    await button('调整节奏').click()
    await page.waitForFunction(() => document.activeElement.id === 'au-rhythm')
    assert.equal(await page.evaluate(() => document.activeElement.id), 'au-rhythm')
    await capture('session-settings', page.locator('.as-editor'))
    await field('任务跟进时长（秒）').fill('29')
    assert.ok(await save.isDisabled())
    await field('任务跟进时长（秒）').fill('780')
    await field('跟进任务，累积目标和条件').uncheck()
    await field('用语义判断没有点名的追问').uncheck()
    await field('会话保留时长（秒）').fill('4')
    assert.ok(await save.isDisabled())
    await field('会话保留时长（秒）').fill('240')
    await field('未答问题补充时长（秒）').fill('0')
    await field('同一人继续问我时允许换话题').uncheck()
    await field('记住同一人的对话').uncheck()
    await button('连发合并').click()
    await capture('adaptive', page.locator('.as-editor'))
    assert.equal(await field('单轮最多合并滑块').inputValue(), '8')
    await field('完整 @ 问句（毫秒）').fill('161')
    assert.ok(await save.isDisabled())
    await field('完整 @ 问句（毫秒）').fill('910')
    await field('仅 @ 等正文（毫秒）').fill('3600')
    await field('任务补充（毫秒）').fill('8100')
    await field('参考成员连发间隔').uncheck()
    await field('等下一条消息（毫秒）').fill('2400')
    await field('最长合并等待（毫秒）').fill('1900')
    assert.ok(await save.isDisabled())
    await field('最长合并等待（毫秒）').fill('6250')
    await page.locator('.as-waits').getByText('封顶 6.25 秒').waitFor()
    await field('按消息内容调整等待时长').uncheck()
    assert.equal(await page.locator('.as-waits').count(), 0)
    await field('按消息内容调整等待时长').check()
    await field('单轮最多合并（条）').fill('5')
    await field('单轮最多合并滑块').press('ArrowRight')
    assert.equal(await field('单轮最多合并（条）').inputValue(), '6')
    await field('等对方说完再回复').uncheck()
    await simulate()
    assert.ok(await button('分条追问').isDisabled())
    await pace()
    await field('等对方说完再回复').check()
    await button('动态冷却').click()
    await field('求助置信度下限（%）').fill('93')
    await field('求助最短间隔（秒）').fill('2')
    await field('繁忙门槛（条/分钟）').fill('11')
    await field('繁忙时主动间隔（%）').fill('200')
    await capture('rhythm', page.locator('.as-editor'))
    await field('按求助和群活跃度调整间隔').uncheck()
    await button('自然语气').click()
    await capture('tone', page.locator('.as-editor'))
    await field('招呼等待上限（毫秒）').fill('8001')
    assert.ok(await save.isDisabled())
    await field('招呼等待上限（毫秒）').fill('0')
    await page
      .locator('.as-editor')
      .getByText(/招呼超时应答已关闭/)
      .waitFor()
    await field('招呼回复上限（字）').fill('15')
    await field('参考最近回复（条）').fill('9')
    await field('避免重复开头和表达').uncheck()
    await field('参考本群最近回复的语气').uncheck()
    await field('闲聊回复上限（字）').fill('27')
    await field('专业回答上限（字）').fill('320')
    await field('少用客服套话').uncheck()
    await field('按聊天内容调整表达').uncheck()
    const editedRhythm = {
      ...advancedPolicy,
      parallel_limit: 4,
      quote_mode: 'always',
      independent_source: false,
      atmosphere_enabled: true,
      atmosphere_window_seconds: 180,
      busy_messages: 14,
      participation_pct: 20,
      task_seconds: 780,
      task_enabled: false,
      implicit_semantic: false,
      adaptive_merge: true,
      learn_intervals: false,
      merge_direct_ms: 910,
      merge_mention_ms: 3600,
      merge_task_ms: 8100,
      greeting_max_chars: 15,
      greeting_timeout_ms: 0,
      style_history_count: 9,
      style_memory: false,
      avoid_repeat: false,
      session_enabled: false,
      session_seconds: 240,
      pending_seconds: 0,
      cross_topic: false,
      merge_enabled: true,
      merge_wait_ms: 2400,
      merge_max_wait_ms: 6250,
      merge_max_messages: 6,
      dynamic_cooldown: false,
      help_confidence_pct: 93,
      help_min_interval_seconds: 2,
      busy_messages_per_minute: 11,
      busy_cooldown_pct: 200,
      natural_voice: false,
      casual_max_chars: 27,
      technical_max_chars: 320,
      avoid_service_tone: false,
    }
    await save.click()
    await details.getByText('已保存的对话节奏').click()
    await details.getByText(/最长 6.25 秒/).waitFor()
    await details.getByText(/同时跟进 4 人 · 始终引用 · 仅微信桌面/).waitFor()
    assert.deepEqual(rules.at(-1).rule.policy, editedRhythm)
    const beforeSamples = [sends.length, rules.length, simulations.length]
    await overviewPage()
    await button('模拟场景').click()
    await page.waitForFunction(() => document.activeElement.id === 'au-scenarios')
    assert.equal(await page.evaluate(() => document.activeElement.id), 'au-scenarios')
    await field('模拟消息').fill('保留我的输入')
    await button('群聊繁忙').click()
    assert.equal(await field('近一分钟消息数').inputValue(), '13')
    await button('公开求助').click()
    await field('距同类回复（秒）').fill('-1')
    assert.ok(await button('模拟判定').isDisabled())
    await field('距同类回复（秒）').fill('8')
    await field('近一分钟消息数').fill('1001')
    assert.ok(await button('模拟判定').isDisabled())
    await field('近一分钟消息数').fill('2')
    assert.equal(simulations.length, beforeSamples[2])
    await button('模拟判定').click()
    await sampleResult.waitFor()
    assert.equal(simulations.at(-1).recent_per_minute, 2)
    assert.equal(simulations.at(-1).elapsed_seconds, 8)
    await button('恢复原输入').click()
    assert.equal(await field('模拟消息').inputValue(), '保留我的输入')
    await button('两人交谈').click()
    assert.equal(await page.locator('.gc-lines li').count(), 3)
    await button('发言偏多').click()
    assert.equal(await page.locator('.gc-lines li').count(), 4)
    await button('多人穿插').click()
    await button('模拟判定').click()
    await sampleResult.getByText('需引用原消息').waitFor()
    const peopleExample = simulations.at(-1)
    assert.equal(peopleExample.sender, '小夏')
    assert.deepEqual(
      peopleExample.recent.map((m) => m.sender),
      ['小夏', '', '小宁', ''],
    )
    assert.equal(peopleExample.use_recent, undefined)
    assert.equal(peopleExample.semantic, false)
    assert.equal(peopleExample.preview, undefined)
    assert.deepEqual([sends.length, rules.length], beforeSamples.slice(0, 2))
    await button('恢复原输入').click()
    assert.equal(await field('模拟消息').inputValue(), '保留我的输入')
    await button('换个话题').click()
    assert.ok(await field('自定义上轮对话').isChecked())
    await button('转问他人').click()
    assert.match(await field('模拟消息').inputValue(), /@小陈/)
    await button('分条追问').click()
    assert.ok(await field('按行模拟连发').isChecked())
    await field('模拟消息').fill('甲\n乙\n丙\n丁\n戊\n己\n庚')
    assert.ok(await button('模拟判定').isDisabled())
    await button('分条追问').click()
    await button('模拟判定').click()
    await sampleResult.getByText('合并 2 条').waitFor()
    const merged = simulations.at(-1)
    assert.equal(merged.text, merged.parts.at(-1))
    assert.deepEqual(merged.parts, ['那能用宏吗？', '我想一次处理好几张表'])
    assert.deepEqual(merged.policy, editedRhythm)
    assert.deepEqual([sends.length, rules.length], beforeSamples.slice(0, 2))
    await capture('scenario', page.locator('.au-sim'))
    await pace()
    await button('会话衔接').click()
    await field('记住同一人的对话').check()
    await field('跟进任务，累积目标和条件').check()
    await field('用语义判断没有点名的追问').check()
    await criteria()
    await field('语义判断').selectOption('true')
    await simulate()
    await button('含蓄追问').click()
    assert.ok(await field('自定义上轮对话').isChecked())
    await button('模拟判定').click()
    await sampleResult.getByText('本次模拟没有调用语义模型。').waitFor()
    assert.equal(simulations.at(-1).semantic, false)
    await button('补充任务条件').click()
    assert.ok(await field('按行模拟连发').isChecked())
    await button('模拟判定').click()
    await sampleResult.getByText('本轮任务').click()
    await sampleResult.getByText('每组至少 3 人').waitFor()
    assert.equal(simulations.at(-1).recent[0].text, '帮我做一张活动分组表')
    assert.deepEqual(simulations.at(-1).parts, ['一共 12 个人', '每组至少 3 人'])
    assert.deepEqual([sends.length, rules.length], beforeSamples.slice(0, 2))
    await capture('task-scenario', page.locator('.au-sim'))
    await pace()
    await button('自然语气').click()
    for (const width of [320, 360, 390, 768, 1024, 1180, 1456]) {
      await page.setViewportSize({ width, height: 900 })
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
        'Session view overflow at ' + width,
      )
    }
    await page.setViewportSize(viewportBeforeRhythm)
    await button('本项恢复默认').click()
    assert.equal(await field('闲聊回复上限（字）').inputValue(), '')
    await button('取消编辑').click()
    await page.reload()
    await showSettings()
    await details.getByText('熟悉大家的记录员').waitFor()
    await intent('多人接话与引用')
    await sourceStatus.getByText('辅助采集当前未启用').waitFor()
    assert.equal(await field('观察时长（秒）').inputValue(), '180')
    assert.equal(await field('微信引用方式').inputValue(), 'always')
    assert.ok(!(await field('启用独立消息源辅助采集').isChecked()))
    await button('恢复多人接话默认值').click()
    assert.equal(await field('同时跟进人数滑块').inputValue(), '3')
    assert.equal(await field('微信引用方式').inputValue(), 'auto')
    assert.ok(await field('启用独立消息源辅助采集').isChecked())
    await button('取消编辑').click()
    await pace()
    await field('会话保留时长（秒）').waitFor()
    assert.equal(await field('会话保留时长（秒）').inputValue(), '240')
    assert.ok(!(await field('记住同一人的对话').isChecked()))
    console.log('PASS  本群会话路径、投递核对、分条合并、动态冷却、自然语气、场景模拟和群配置持久化。')
    const readLink = (name, view = 'overview') =>
      page.goto(origin + '/#automation?' + new URLSearchParams({ chat: name, view }))
    const countBeforeLinks = [rules.length, sends.length, simulations.length]
    const inspectDecision = (name, decision) =>
      page.goto(origin + '/#automation?' + new URLSearchParams({ chat: name, decision }))
    await inspectDecision(other, '124')
    await panel.getByText(/第 124 次决策/).waitFor()
    await panel.getByText('群聊繁忙，延长主动回复间隔。').waitFor()
    assert.equal(await rounds.nth(1).getAttribute('aria-pressed'), 'true')
    await inspectDecision(other, '221')
    await panel.getByText(/近期判定中未找到第 221 次决策/).waitFor()
    assert.ok(!await pathView.isVisible())
    await panel.getByText('查看最新判定').click()
    assert.equal(await rounds.nth(0).getAttribute('aria-pressed'), 'true')
    await inspectDecision(primary, '124')
    await panel.getByText(/近期判定中未找到第 124 次决策/).waitFor()
    assert.doesNotMatch(await panel.innerText(), /外群原话|群聊繁忙，延长主动回复间隔/)
    assert.deepEqual([rules.length, sends.length, simulations.length], countBeforeLinks)
    await readLink(primary, 'records')
    await state.getByText(new RegExp(primary)).waitFor()
    await page.locator('.au-drafts').waitFor()
    await page.goto(origin + '/#automation?view=simulate')
    await field('模拟消息').waitFor()
    assert.equal(await field('选择受管群').inputValue(), primary)
    await readLink(other, 'simulate')
    await state.getByText(new RegExp(other)).waitFor()
    await field('模拟消息').fill('切换分区后保留')
    await readLink(other, 'settings')
    await criteria()
    await field('评分门槛').fill('29')
    page.once('dialog', (d) => d.dismiss())
    await readLink(primary)
    await page.waitForFunction(() => location.hash.includes('view=settings'))
    assert.equal(await field('选择受管群').inputValue(), other)
    assert.equal(await field('评分门槛').inputValue(), '29')
    await simulate()
    assert.equal(await field('模拟消息').inputValue(), '切换分区后保留')
    await button('取消编辑').click()
    await readLink('未保存的群')
    await page.getByText(/没有找到这个群的已保存规则/).waitFor()
    assert.equal(await field('选择受管群').inputValue(), other)
    await readLink(primary, 'settings')
    await page.reload()
    await state.getByText(new RegExp(primary)).waitFor()
    await criteria()
    await field('评分门槛').waitFor()
    await field('选择受管群').selectOption(other)
    await state.getByText(new RegExp(other)).waitFor()
    assert.deepEqual([rules.length, sends.length, simulations.length], countBeforeLinks)
    await page.setViewportSize({ width: 1456, height: 1680 })
    await capture('settings-desk', page.locator('.au-root'))
    for (const width of [320, 390, 768, 1024, 1456]) {
      await page.setViewportSize({ width, height: 860 })
      for (const show of [overviewPage, simulate, historyPage, () => button('群设置').click()]) {
        await show()
        assert.ok(
          await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
          'automation section overflow at ' + width,
        )
      }
    }
    await page.setViewportSize(viewportBeforeRhythm)
    await overviewPage()
    await page.locator('.ad-links button').last().press('Enter')
    await field('每小时回复上限').waitFor()
    await page.getByLabel('查看全部群状态').click()
    await page.keyboard.press('Escape')
    assert.equal(await page.locator('.ad-list').evaluate((el) => el.open), false)
    await page.getByLabel('查看全部群状态').click()
    await button('管理 ' + primary).click()
    await state.getByText(new RegExp(primary)).waitFor()
    console.log('PASS  自动接话工作区、分区直达、未保存保护、键盘操作和多尺寸布局。')
    assert.equal(await field('活跃度').inputValue(), '')
    assert.equal(await field('会话保留时长（秒）').inputValue(), '')
    await intent('多人接话与引用')
    await sourceStatus.getByText(/辅助采集未连接/).waitFor()
    assert.equal(await field('微信引用方式').inputValue(), 'auto')
    assert.equal(await field('同时跟进人数（人）').inputValue(), '')
    assert.ok(await field('启用独立消息源辅助采集').isChecked())
    await simulate()
    assert.ok(await button('明确 @ 我').isEnabled())
    await button('明确 @ 我').click()
    assert.ok((await field('模拟消息').inputValue()).startsWith('@' + nickname))
    await button('先 @ 后提问').click()
    await button('模拟判定').click()
    await sampleResult.getByText('免冷却').waitFor()
    assert.deepEqual(simulations.at(-1).parts, ['@' + nickname, '明天的分组表怎么排？'])
    await button('恢复原输入').click()
    await overviewPage()
    assert.doesNotMatch(await panel.innerText(), /外群原话|沿用上一轮|保留各表表头/)
    await criteria()
    assert.equal(await selfName.inputValue(), nickname)
    await field('评分门槛').fill('25')
    assert.ok(await save.isDisabled())
    await button('取消编辑').click()
    await button('立即停止').click()
    await page.locator('.au-list').getByText('1 / 2 已启用').waitFor()
    assert.equal(managed.get(primary).mode, 'off')
    assert.equal(managed.get(other).mode, 'draft')
    await button('全部停止').click()
    await page.locator('.au-list').getByText('0 / 2 已启用').waitFor()
    assert.equal(stopped, 1)
    assert.ok(await button('全部停止').isDisabled())
    page.once('dialog', (d) => d.accept())
    await button('删除规则').click()
    await page.locator('.au-list').getByText('0 / 1 已启用').waitFor()
    assert.deepEqual(removed, [primary])
    assert.equal(await field('评分门槛').inputValue(), '31')
    page.once('dialog', (d) => d.accept())
    await button('删除规则').click()
    await page.locator('.au-list').getByText('0 / 0 已启用').waitFor()
    await refresh()
    await button('使用当前群').waitFor()
    assert.equal(await selfName.inputValue(), '')
    assert.equal(await field('评分门槛').inputValue(), '')
    assert.deepEqual(removed, [primary, other])
    assert.equal(sends.length, 2)
    assert.deepEqual(errors, [])
    console.log('PASS  多群独立策略、语义判断、连续追问、接话模拟、单群及全部停止和删除。')
    await page.goto(origin + '/#inbox')
    await waitChat(other)
    await editor.fill('在乙群引用测试')
    uncertain = false
    await page.locator('.msg').last().hover()
    await nativeReply.click()
    await send.click()
    await modal.locator('.confirm-quote').getByText(question).waitFor()
    await final.click()
    await waitDraft('')
    assert.equal(sends.length, 3)
    assert.equal(sends.at(-1).chat, other)
    assert.deepEqual(sends.at(-1).quote, { sender: '小禾', text: question })
    await page.goto(origin + '/#test')
    const fits = async () =>
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    await field('选择群聊').selectOption(groups[0].username)
    await field('待判断的消息').fill('怎么交接？')
    await button('评分调试').click()
    await page.getByText('建议接话').waitFor()
    await button('生成回复预览').click()
    await field('回复正文').waitFor()
    await field('原生蓝色 @').check()
    await field('要提及的成员').selectOption(member.member_username)
    await fits()
    await button('发送到微信').click()
    await page
      .locator('dialog')
      .getByText(/原生 @小甲/)
      .waitFor()
    assert.ok(await button('确认发送到微信').isDisabled())
    await field('输入完整目标群名确认').fill(groups[1].display_name)
    assert.ok(await button('确认发送到微信').isDisabled())
    await button('返回修改').click()
    assert.equal(calls.length, 0)
    await button('粘贴到微信（不发送）').click()
    await button('确认粘贴草稿').click()
    await button('已核对微信，重新操作').click()
    assert.equal(calls.length, 1)
    assert.equal(calls[0].name, '/api/reply/draft')
    assert.equal(calls[0].payload.details.mention_required, true)
    assert.equal(calls[0].payload.mention.member_username, member.member_username)
    await button('发送到微信').click()
    await field('输入完整目标群名确认').fill(groups[0].display_name)
    await button('确认发送到微信').click()
    await page
      .locator('.lab-ok')
      .filter({ hasText: /已提交，请在微信核对/ })
      .waitFor()
    assert.equal(calls[1].name, '/api/reply/send')
    await button('群聊日报').click()
    await field('接收群').selectOption(groups[1].username)
    await fits()
    await button('粘贴日报到微信（不发送）').click()
    await page
      .locator('dialog')
      .getByText(/分享范围/)
      .waitFor()
    await button('返回修改').click()
    assert.equal(calls.length, 2)
    await button('粘贴日报到微信（不发送）').click()
    await button('确认粘贴草稿').click()
    await button('已核对微信，重新操作').click()
    assert.equal(calls[2].payload.send, false)
    await button('发送日报').click()
    await field('输入完整目标群名确认').fill(groups[1].display_name)
    await button('确认发送到微信').click()
    await button('已核对微信，重新操作').waitFor()
    assert.equal(calls[3].payload.send, true)
    assert.equal(calls[3].payload.source_chat_username, groups[0].username)
    assert.equal(calls[3].payload.target_chat_username, groups[1].username)
    assert.ok(calls.every((c) => c.payload.confirm_action === true))
    await button('发件记录').click()
    await field('仅看失败').check()
    await page.locator('.lab-outbox summary').first().click()
    await page.getByText(/失败原因.*模拟旧发送失败/).waitFor()
    await fits()
    useChats = false
    await page.goto(origin + '/#inbox')
    await page.goto(origin + '/#test')
    await page.getByText(/没有可用的同步群聊/).waitFor()

    assert.deepEqual(errors, [])
    console.log('PASS  回复调试、原生 @ 复核、取消、确认、跨群日报、失败记录和未同步提示。')
    await page.goto(origin + '/#settings')
    await page.locator('.ws-schedule').getByText('5 分钟').waitFor()
    const startup = field('启动时自动登录'),
      nightly = field('夜间自动重启微信'),
      watch = field('持续检查登录状态')
    assert.equal(probes, 0)
    const checkOnce = button('检查一次')
    const desktopSection = page.getByRole('button', { name: /^登录与重启/ })
    const guardSection = page.getByRole('button', { name: /^掉线守护/ })
    assert.ok((await startup.isChecked()) && (await nightly.isChecked()))
    assert.ok(await checkOnce.isHidden())
    await guardSection.click()
    assert.ok(await checkOnce.isDisabled())
    assert.ok(await watch.isEnabled())
    await desktopSection.click()
    await field('启动时间').fill('23:59')
    assert.ok(await button('保存桌面设置').isDisabled())
    await field('启动时间').fill('00:03')
    await startup.uncheck()
    await nightly.uncheck()
    await guardSection.click()
    assert.ok(await watch.isEnabled())
    assert.match(await desktopSection.innerText(), /未保存/)
    await desktopSection.click()
    assert.ok(!(await nightly.isChecked()) && !(await startup.isChecked()))
    await button('保存桌面设置').click()
    await page.getByText('夜间计划已关闭').waitFor()
    await guardSection.click()
    await watch.check()
    await field('掉线确认').fill('1')
    assert.ok(await button('保存守护设置').isDisabled())
    await field('掉线确认').fill('3')
    await field('桌面登录宽限期').fill('150')
    await field('重试间隔').fill('600')
    await button('保存守护设置').click()
    await page.locator('.ws-badge').filter({ hasText: '已启用' }).first().waitFor()
    await desktopSection.click()
    assert.ok((await startup.isEnabled()) && (await nightly.isEnabled()))
    await guardSection.click()
    assert.equal(settingsUpdates.length, 2)
    assert.equal(settingsUpdates[0].auto_login, false)
    assert.equal(settingsUpdates[0].nightly_restart, false)
    assert.equal(settingsUpdates[1].login_guard.enabled, true)
    assert.equal(settingsUpdates[1].login_guard.offline_confirmations, 3)
    assert.equal(settingsUpdates[1].login_guard.relogin_grace_seconds, 150)
    assert.equal(settingsUpdates[1].login_guard.relogin_cooldown_seconds, 600)
    assert.ok(!JSON.stringify(settingsUpdates).includes('fixture-only'))
    const previousViewport = page.viewportSize()
    await page.setViewportSize({ width: 360, height: 830 })
    assert.ok(await checkOnce.isEnabled())
    page.once('dialog', (d) => d.dismiss())
    await checkOnce.click()
    assert.equal(guardChecks.length, 0)
    // Another administrator has enabled the desktop policy since the form loaded.
    desktopPolicy = { ...desktopPolicy, auto_login: true }
    page.once('dialog', (d) => d.accept())
    await checkOnce.click()
    await page.getByText(/已取消检查/).waitFor()
    assert.equal(guardChecks.length, 0)
    desktopPolicy = { ...desktopPolicy, auto_login: false }
    let guardNotice = ''
    page.once('dialog', (d) => {
      guardNotice = d.message()
      return d.accept()
    })
    await checkOnce.click()
    await page.getByText(/已点击登录，等待手机确认/).waitFor()
    assert.match(guardNotice, /点击登录/)
    assert.deepEqual(guardChecks, [{ force_action: false, force_notify: false, confirm_action: true }])
    await field('检查间隔').fill('123')
    assert.ok(await checkOnce.isDisabled())
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= 360))
    await page.goto(origin + '/#services')
    await page.locator('.ws-badge').filter({ hasText: '等待登录' }).waitFor()
    await button('重新检测').click()
    await page.locator('.ws-badge').filter({ hasText: '已识别窗口' }).waitFor()
    assert.equal(probes, 2)
    assert.equal(purges.length, 0)
    assert.ok(await button('清理旧记录').isHidden())
    await page.locator('summary').filter({ hasText: '清理运行记录' }).click()
    page.once('dialog', (d) => d.dismiss())
    await button('清理旧记录').click()
    assert.equal(purges.length, 0)
    let cleanupNotice = ''
    page.once('dialog', (d) => {
      cleanupNotice = d.message()
      return d.accept()
    })
    await button('清理旧记录').click()
    await page.getByText('共清理 16 条记录').waitFor()
    await page.getByText('已清理 6 条', { exact: true }).waitFor()
    assert.match(cleanupNotice, /回复发件箱/)
    assert.match(cleanupNotice, /无法撤销/)
    assert.deepEqual(purges, [
      {
        confirm_action: true,
        limits: {
          ingest_runs: 1000,
          ai_index_runs: 1000,
          ai_memory_extract_runs: 300,
          agent_skill_runs: 500,
          reply_outbox: 300,
        },
      },
    ])
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= 360))
    await page.setViewportSize(previousViewport)
    console.log('PASS  守护检查禁用、取消、配置变化拦截与执行，清理确认、保留数量和 360px 布局。')
    assert.equal(settingsUpdates.length, 2)
    assert.deepEqual(errors, [])
    console.log('PASS  跨午夜计划、守护与自动登录协同、凭据隔离和只读服务探测。')

    await page.goto(origin + '/#persona')
    const character = page.getByRole('textbox', { name: '性格设定' })
    await character.waitFor()
    assert.equal(await character.inputValue(), '保留人格')
    await character.fill('简短一点')
    await button('风格设置').click()
    assert.ok(await character.isHidden())
    await button('群人格库').click()
    await page.getByText(/仅有群名单/).waitFor()
    await button('基础人格').click()
    assert.equal(await character.inputValue(), '简短一点')
    await page.setViewportSize({ width: 320, height: 700 })
    for (const part of ['基础人格', '风格设置', '群人格库']) {
      await button(part).click()
      await fits()
    }
    await page.setViewportSize(previousViewport)
    assert.equal(updates.length, 0)
    assert.deepEqual(errors, [])
    console.log('PASS  人格分区保留修改、归档为空时指引与 320px 布局。')

    useChats = true
    await page.goto(origin + '/#talk')
    const saveTalk = button('保存策略')
    await field('评分门槛').waitFor()
    assert.equal(await field('评分门槛').inputValue(), '38')
    assert.ok(await saveTalk.isDisabled())
    await field('评分门槛').fill('101')
    await page.locator('.talk-modes button').filter({ hasText: '活跃' }).click()
    assert.ok(await saveTalk.isDisabled())
    await page.locator('.talk-modes button').filter({ hasText: '正常' }).click()
    await field('评分门槛').fill('0')
    assert.ok(await field('轮询间隔（秒）').isHidden())
    await button('运行与频率').click()
    await field('轮询间隔（秒）').fill('')
    await button('群与成员').click()
    assert.ok(await saveTalk.isDisabled())
    await button('运行与频率').click()
    await field('轮询间隔（秒）').fill('1.75')
    await button('群与成员').click()
    await page.locator('.talk-allowed summary').click()
    assert.equal(
      await page.getByRole('textbox', { name: '每行一个完整群名或群 ID' }).inputValue(),
      '含，逗号的群',
    )
    await page.locator('.talk-allowed summary').click()
    await field('继承默认评分').uncheck()
    await field('分群门槛').fill('55')
    await field('分群门槛').fill('')
    await field('排除成员名或 ID').fill('不可跨群')
    await page.setViewportSize({ width: 320, height: 700 })
    for (const part of ['默认模式', '运行与频率', '评分说明', '群与成员']) {
      await button(part).click()
      await fits()
    }
    await page.setViewportSize(previousViewport)
    assert.equal(await field('排除成员名或 ID').inputValue(), '不可跨群')
    await field('管理目标群').selectOption(groups[1].username)
    assert.equal(await field('排除成员名或 ID').inputValue(), '')
    await field('管理目标群').selectOption(groups[0].username)
    await field('排除成员名或 ID').fill('值班用户')
    await field('排除成员名或 ID').press('Enter')
    assert.equal(updates.length, 0)
    await fits()
    await saveTalk.click()
    await page.getByText('全局接话设置已保存').waitFor()
    assert.equal(updates.length, 1)
    assert.deepEqual(updates[0].reply_sender.allowed_chats, ['含，逗号的群'])
    assert.deepEqual(updates[0].reply_sender.excluded_members_by_chat, { [groups[0].username]: ['值班用户'] })
    assert.equal(updates[0].reply_sender.poll_interval_seconds, 1.75)
    assert.equal(updates[0].talk_modes.normal.threshold, 0)
    assert.equal(updates[0].chat_reply_settings[groups[0].username].threshold_override, null)
    assert.equal(updates[0].agent.personality, undefined)
    assert.equal(updates[0].login_guard, undefined)
    assert.equal(updates[0].llm_profiles, undefined)
    await button('默认模式').click()
    await field('评分门槛').fill('40')
    talk.agent.reply_mode = 'active'
    await saveTalk.click()
    await page.getByText(/配置已在别处更改/).waitFor()
    assert.equal(updates.length, 1)
    assert.deepEqual(errors, [])
    console.log(
      'PASS  全局策略、跨页签数值校验、分群继承、排除名单、配置冲突和无关字段隔离。所有请求均由本地模拟接口处理。',
    )
  } finally {
    await browser.close()
  }
}

browserTest().catch((error) => {
  console.error(error)
  process.exitCode = 1
})
