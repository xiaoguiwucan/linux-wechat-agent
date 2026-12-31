// Block individual endpoints until the UI proves a menu can be used without
// them. No arbitrary sleeps, live WeChat, credentials, or external requests.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { chromium } = require('playwright')

const root = path.resolve(__dirname, '../build')
const origin = 'https://navigation.invalid'
const chats = [
  { username: 'first@chatroom', display_name: '同名群', is_group: true },
  { username: 'second', display_name: '同名群', is_group: 1, source: 'workspace' },
  { username: 'contact', display_name: '联系人', is_group: 0 },
]
const guard = {
  enabled: false,
  auto_click_relogin: false,
  check_interval_seconds: 60,
  stale_sync_minutes: 5,
  notify_enabled: true,
  recovery_notify_enabled: true,
  notify_channel: 'clawbot_http',
  notify_token_configured: false,
  notify_target: '',
  notify_template: '离线通知文案',
  notify_repeat_minutes: 30,
}
function barrier() {
  let release
  const wait = new Promise((resolve) => {
    release = resolve
  })
  return { wait, release }
}

async function main() {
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
  const config = barrier(),
    claw = barrier(),
    desktop = barrier(),
    directory = barrier()
  const oldDb = barrier(),
    skills = barrier(),
    oldQuery = barrier(),
    settings = barrier()
  const barriers = [config, claw, desktop, directory, oldDb, skills, oldQuery, settings]
  try {
    const ctx = await browser.newContext({ offline: true, serviceWorkers: 'block' })
    const errors = [],
      gets = []
    const run = {
      started_at: '2026-12-29T12:00:00Z',
      finished_at: null,
      ok: true,
      message_count: 12,
      facts_count: 3,
      people_count: 2,
    }
    const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
    let upload, patch
    const runtimeSettings = new Map()
    let insightsWrongChat = false
    let traceFailure = false
    const traceChats = []
    const allEvents = [
      {
        id: 8,
        stage: 'delivery',
        status: 'error',
        detail: '投递前发现草稿，已停止',
        elapsed_ms: 510,
        trace_id: 'round-2',
      },
      { id: 7, stage: 'reply', status: 'ok', detail: '完成回复生成', elapsed_ms: 1620, trace_id: 'round-2' },
      { id: 6, stage: 'vision', status: 'ok', detail: '完成图片分析', elapsed_ms: 860, trace_id: 'round-2' },
      { id: 5, stage: 'receive', status: 'ok', detail: '接收到图片', elapsed_ms: 47, trace_id: 'round-2' },
      {
        id: 4,
        stage: 'merge',
        status: 'wait',
        detail: '等待同一位群友补充文字',
        elapsed_ms: 1100,
        trace_id: 'round-1',
        chat: '甲群',
      },
      { id: 3, stage: 'window', status: 'ok', detail: '已核对群窗口', elapsed_ms: 10, trace_id: '' },
      { id: 2, stage: 'decision', status: 'skip', detail: '不是当前对话对象', elapsed_ms: 4, trace_id: '' },
      {
        id: 1,
        stage: 'recall',
        status: 'ok',
        detail: '仅甲群可见的阶段',
        elapsed_ms: 196,
        trace_id: 'round-2',
        chat: '甲群',
      },
    ].map((row) => ({ at: '2026-12-29T07:16:1' + row.id + 'Z', chat: '乙群', sender: '小林', ...row }))
    let changed = false,
      retry = false
    const count = (name) => gets.filter((path) => path === name).length
    await ctx.route('**/*', async (route) => {
      const req = route.request(),
        url = new URL(req.url()),
        name = url.pathname
      const json = (value) => route.fulfill({ json: value })
      const deny = () => {
        errors.push(req.method() + ' ' + name)
        return route.abort('blockedbyclient')
      }
      if (url.origin !== origin) return deny()
      if (req.method() === 'POST') {
        if (name === '/v1/diagnostics')
          return json({ matched: true, model: 'local', elapsed_ms: 820, description: '红圆蓝方' })
        if (name === '/v1/group-runtime') {
          patch = req.postDataJSON()
          const last = runtimeSettings.get(patch.chat) || {}
          if (JSON.stringify(last) !== JSON.stringify(patch.expected))
            return json({ ok: false, error: '旧的群设置已过期' })
          runtimeSettings.set(patch.chat, { ...last, ...patch.settings })
          return json({ ok: true })
        }
        if (name === '/api/photos/upload' && !upload) {
          upload = req.postDataJSON()
          return json({ ok: true, chat_username: 'second', message_uid: 'new-image', duplicate: false })
        }
        if (name !== '/api/config' || changed || req.postDataJSON().login_guard.notify_template !== '新文案')
          return deny()
        changed = true
        guard.notify_template = '新文案'
        return json({ config: { login_guard: guard } })
      }
      if (req.method() !== 'GET') return deny()
      if (/^\/(?:mark\.svg|assets\/[\w.-]+\.(?:js|css|svg|woff2?))?$/.test(name)) {
        return route.fulfill({ path: path.join(root, name === '/' ? 'index.html' : name.slice(1)) })
      }
      gets.push(name)
      if (name === '/v1/deliveries') return json({ items: [] })
      if (name === '/v1/traces') {
        traceChats.push(url.searchParams.get('chat'))
        if (traceFailure) return route.fulfill({ status: 503, json: { error: '暂时无法读取事件' } })
        // Include another group's rows even in a scoped result to verify isolation.
        return json({
          items: allEvents,
          windows: [
            { chat: '甲群', status: 'wait', detail: '正在打开独立群窗口' },
            { chat: '乙群', status: 'ok', detail: '正在监听独立窗口' },
          ],
        })
      }
      if (name === '/v1/recovery')
        return json({
          chat: url.searchParams.get('chat'),
          enabled: true,
          phase: 'idle',
          recovered: 1,
          pending: 0,
          mentions: 0,
        })
      if (name === '/v1/recovery-history')
        return json({
          items: [
            {
              seq: 1,
              status: 'recovered',
              text: '历史消息只补收',
              sender: '甲',
              time: '2026-12-30T00:40:00Z',
            },
          ],
        })
      if (name === '/v1/rules')
        return json({
          rules: [
            { chat: '甲群', mode: 'auto', policy: { semantic: true, hourly_limit: 2 } },
            { chat: '乙群', mode: 'auto', policy: { semantic: false, atmosphere_enabled: false, quote_mode: 'off' } },
          ],
        })
      if (name === '/v1/topic-insights') {
        const chat = insightsWrongChat ? '甲群' : url.searchParams.get('chat')
        const days = runtimeSettings.get(chat)?.topic_profile_days || 7
        const learned = [{ name: '天文观测', count: 5, speakers: 3, weight: 72 }]
        const review = {
          subject: '城市观星', kind: 'article', verdict: 'reply', audience: 'group', reason: '可以补充观测角度',
          candidate: '赶上晴天才有戏呀', confidence_pct: 83, threshold_pct: 71, base_pct: 75,
          dynamic: true, interest_pct: 62, intrusion_pct: 0, value_pct: 73, natural_pct: 88,
          modifiers: [{ label: '兴趣契合', delta: -6 }, { label: '近期发言占比', delta: 2 }],
        }
        const row = {
          id: 6, time: '2026-12-30T07:15:38Z', decision: 'silent', delivery: 'observed',
          topic_public: true, topic_candidate: 'article', topic_review_detail: review, sender: '不展示此昵称',
        }
        return json({
          ok: true, chat,
          profile: { enabled: true, learned: chat === '甲群' ? [] : learned, manual: [], days, min: 2 },
          items: chat === '甲群' ? [] : [
            row,
            { ...row, id: 5, delivery: 'confirmed', decision: 'reply', topic_join: true },
            { ...row, id: 4, delivery: 'uncertain', decision: 'reply' },
            { ...row, id: 3, delivery: 'skipped', reason: '已达到本群上限', topic_review_detail: null },
            { ...row, id: 2, delivery: 'pending', decision: 'reply', topic_review_detail: { ...review, profile_available: false } },
            { ...row, id: 1, delivery: 'skipped', topic_public: false,
              topic_review_detail: { verdict: 'directed', audience: 'directed', candidate: '定向内容不可见' } },
            { ...row, id: 7, delivery: 'skipped', confidence: 0.68, topic_review_detail: null },
          ],
        })
      }
      if (name === '/v1/diagnostics') {
        const chat = url.searchParams.get('chat')
        const expected = runtimeSettings.get(chat) || {}
        return json({
          chat,
          version: '0.25.0 · 离线示例',
          mode: 'auto',
          expected,
          settings: {
            window_monitor: true,
            trace_enabled: true,
            image_max_edge: 640,
            image_capture_retries: 3,
            image_followup_seconds: 600,
            image_merge_ms: 3500,
            image_casual: true,
            ...(chat === '甲群'
              ? {
                  image_question_wait_ms: 12000,
                  image_late_seconds: 30,
                  direct_retry_limit: 2,
                  direct_retry_seconds: 45,
                  quote_direct: false,
                  quote_image: true,
                  room_isolation: true,
                  room_recovery_seconds: 15,
                  recovery_pages: 3,
                  feed_dedup_seconds: 30,
                  natural_chat: true,
                  topic_hourly_limit: 6, // old saved limit, shown as five
                  topic_interest: '',
                  interest_bonus: 12,
                  quiet_bonus: 8,
                  quiet_minutes: 30,
                  answered_penalty: 20,
                }
              : {}),
            image_capture: false,
            image_analyze: false,
            image_engine: 'local_vlm',
            image_window_seconds: 120,
            image_timeout_seconds: 45,
            image_max_tokens: 192,
            image_prompt: '',
            image_max_mb: 8,
            recall_limit: 6,
            recall_enabled: true,
            recall_days: 30,
            recall_half_life_days: 14,
            recall_min_confidence_pct: 65,
            recall_min_score_pct: 25,
            recovery_enabled: true,
            recovery_limit: 100,
            recovery_lookback_hours: 24,
            async_queue_limit: 8,
            async_plan_timeout_seconds: 60,
            async_queue_ttl_seconds: 120,
            ...expected,
          },
          reply: { agent: true, allowed: true },
          vision: { model: 'local', automatic: true },
          monitor: { status: '已开启', async: { phase: 'awaiting_image', queued: 0 } },
          photos: { status: 'idle', captured: 0, pending: 0, analyzed: 0, failed: 0 },
        })
      }
      if (name === '/v1/live') return json({ sessions: [], messages: [], logged_in: false, active: '' })
      if (name === '/v1/overview') return json({ archive: {}, deliveries: { items: [] } })
      if (name === '/api/status-lite') {
        await (changed ? settings : config).wait
        return json({ config: { login_guard: guard } })
      }
      if (name === '/api/login-guard/state') return json({ login_guard: guard })
      if (name === '/api/clawbot/status') {
        await claw.wait
        return json({ clawbot: { exists: false, running: false, port: 1234, bots: [] } })
      }
      if (name === '/api/desktop-settings') {
        await desktop.wait
        return json({
          settings: {
            auto_login: true,
            nightly_restart: true,
            delay_seconds: 3,
            stop_time: '04:00',
            start_time: '04:05',
          },
          running: true,
        })
      }
      if (name === '/api/chats') {
        await directory.wait
        if (retry) {
          retry = false
          return json({ ok: false, error: '离线目录异常' })
        }
        return json({ chats })
      }
      const chat = url.searchParams.get('chat')
      if (name === '/api/memory/databases') {
        if (chat === chats[0].username) await oldDb.wait
        return json({
          chat_username: chat,
          databases: [],
          modules: [],
          total_size: chat === 'second' ? '22 KB' : '11 KB',
        })
      }
      if (name === '/api/photos') {
        if (chat !== 'second') return deny()
        return json({
          chat_username: chat,
          engine: 'ocr',
          auto: { enabled: false },
          items: [
            ...(upload ? [{ chat_username: chat, message_uid: 'new-image', summary: '离线原图' }] : []),
            { chat_username: chat, message_uid: 'b', summary: '乙群照片' },
            { chat_username: chats[0].username, message_uid: 'a', summary: '其他群照片' },
          ],
        })
      }
      if (name === '/api/memory/review') {
        if (chat === chats[0].username) await oldQuery.wait
        return json({
          runs: [{ ...run, chat_username: chat }],
          semantic_memory: {
            summaries: [{ summary: '占位提示', synthetic: true }],
            people: [{ person_id: 1, display_name: chat === 'second' ? '乙群人物' : '其他群人物' }],
          },
        })
      }
      if (name === '/api/skills') {
        await skills.wait
        return json({
          skills: [
            { skill_id: 'web-search', name: '联网搜索', source: 'builtin', enabled: false, config: {} },
          ],
          runs: [],
        })
      }
      return deny()
    })
    const page = await ctx.newPage()
    page.on('pageerror', (e) => errors.push(e.message))
    page.setDefaultTimeout(5000)
    const menu = (id) =>
      page
        .locator('a[href="#' + id + '"]:visible')
        .first()
        .click()
    const byText = (text) => page.getByText(text, { exact: true }).first()
    const click = (name) => page.getByRole('button', { name, exact: true }).click()
    const template = page.locator('.nt-page textarea')
    const group = page.locator('.dv-toolbar select')
    await page.goto(origin + '/#notifications')
    await template.waitFor()
    assert.ok(await template.isDisabled())
    await click('Webhook')
    await page.getByLabel('Webhook 接收地址').waitFor()
    config.release()
    await page.waitForFunction(() => document.querySelector('.nt-page textarea')?.value === '离线通知文案')
    assert.ok(await template.isEnabled(), 'Clawbot 不得阻塞提醒设置')
    assert.ok(await page.getByLabel('Webhook 接收地址').isVisible(), '配置返回不得覆盖手动切换的渠道')
    await menu('settings')
    await byText('掉线守护').click()
    await byText('持续检查登录状态').waitFor()
    assert.ok(await page.getByRole('button', { name: '检查一次' }).isDisabled())
    desktop.release()
    claw.release()
    await menu('notifications')
    await template.fill('新文案')
    await click('保存设置')
    await click('确认保存')
    await byText('已保存提醒设置').waitFor()
    assert.equal(count('/api/status-lite'), 1, '复用只读设置')
    await menu('memory')
    await page.getByRole('tablist', { name: '记忆管理分区' }).waitFor()
    await menu('database')
    await byText('数据库文件').waitFor()
    const slow = page.waitForRequest((r) => r.url().includes('/api/memory/databases?'))
    directory.release()
    await slow
    const late = page.waitForResponse((r) => r.url().includes('chat=first'))
    assert.equal(await group.locator('option').count(), 2)
    await group.selectOption('second')
    await byText('22 KB').waitFor()
    oldDb.release()
    await (await late).finished()
    assert.ok(await byText('22 KB').isVisible())
    await menu('photos')
    await byText('乙群照片').waitFor()
    assert.equal(await group.inputValue(), 'second')
    assert.ok(!(await page.locator('main').innerText()).includes('其他群照片'))
    assert.equal(count('/api/status-lite'), 2, '保存设置后失效，同一次慢读取应复用')
    settings.release()
    await menu('memory')
    const groups = page.getByLabel('选择群聊', { exact: true })
    await byText('乙群人物').waitFor()
    assert.equal(await groups.inputValue(), 'second')
    await page.getByText(/普通记录保留 30 天/).waitFor()
    const first = page.waitForRequest((r) => r.url().includes('/api/memory/review?chat=first'))
    await groups.selectOption(chats[0].username)
    await first
    await groups.selectOption('second')
    await byText('乙群人物').waitFor()
    oldQuery.release()
    assert.equal(count('/api/chats'), 1)
    retry = true
    await page.locator('.mh-toolbar').getByRole('button', { name: '刷新' }).click()
    await page.getByText(/离线目录异常/).waitFor()
    await click('重试')
    await byText('乙群人物').waitFor()
    assert.equal(count('/api/chats'), 3, '显式刷新和重试必须重新请求')
    await page.getByRole('tab', { name: '记忆层' }).click()
    await byText('最近提取未确认完成').waitFor()
    const summary = page.locator('.mh-stat').filter({ hasText: '群摘要' })
    assert.equal(await summary.locator('strong').innerText(), '0')
    run.finished_at = '2026-12-29T12:03:00Z'
    run.ok = false
    run.error = '离线模型异常'
    await page.locator('.mh-toolbar').getByRole('button', { name: '刷新' }).click()
    await byText('最近提取失败').waitFor()
    await byText('离线模型异常').waitFor()
    run.ok = true
    await page.locator('.mh-toolbar').getByRole('button', { name: '刷新' }).click()
    await byText('最近提取成功').waitFor()
    await byText('3 条事实').waitFor()
    await menu('tools')
    await menu('skills')
    await page.getByRole('tablist', { name: '技能面板' }).waitFor()
    skills.release()
    await byText('联网搜索').waitFor()
    assert.equal(count('/api/skills'), 1)
    assert.equal(count('/v1/live'), 1)
    await menu('settings')
    await menu('notifications')
    await page.waitForFunction(() => document.querySelector('.nt-page textarea')?.value === '新文案')
    assert.ok(await page.evaluate(() => !JSON.stringify([sessionStorage, localStorage]).includes('新文案')))
    await menu('memory')
    await menu('photos')
    await byText('乙群照片').waitFor()
    const uploadBox = page.waitForEvent('filechooser')
    await click('上传原图')
    await (
      await uploadBox
    ).setFiles({
      name: 'tiny.png',
      mimeType: 'image/png',
      buffer: Buffer.from(png, 'base64'),
    })
    await byText('离线原图').waitFor()
    assert.deepEqual(upload, { chat: 'second', base64: png })
    await menu('settings')
    await menu('diagnostics')
    await byText('接话链路').waitFor()
    await click('测试视觉模型')
    await page.getByText(/样图匹配/).waitFor()
    await click('原图与视觉')
    const capture = page.getByRole('switch', { name: /自动获取微信原图/ })
    await capture.check()
    await click('长期记忆')
    await page.locator('.dx-slider input').first().press('ArrowRight')
    await click('多群调度')
    await page.locator('.dx-slider input').first().press('ArrowRight')
    await page.locator('.dx-tabs').getByText('在线与补收').click()
    await byText('历史消息只补收').waitFor()
    assert.ok(await page.getByRole('button', { name: '立即补收' }).isDisabled())
    await page.locator('.dx-slider input').first().press('ArrowRight')
    await click('保存本群设置')
    await page.waitForFunction(() => document.querySelector('.dx footer .primary')?.disabled === true)
    await click('原图与视觉')
    assert.ok(await capture.isChecked())
    assert.deepEqual(patch, {
      chat: '甲群',
      expected: {},
      settings: { image_capture: true, recall_limit: 7, async_queue_limit: 9, recovery_lookback_hours: 25 },
    })
    await page.getByLabel('诊断群组').selectOption('乙群')
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('乙群'))
    assert.ok(!(await capture.isChecked()))
    for (const width of [320, 360, 768, 1130, 1440]) {
      await page.setViewportSize({ width, height: 800 })
      for (const name of ['连续对话', '接话习惯', '原图与视觉', '长期记忆', '多群调度', '在线与补收', '诊断总览']) {
        await click(name)
        const sw = await page.evaluate(() => document.documentElement.scrollWidth)
        assert.ok(sw <= width + 1, name + ' overflows ' + width + ' => ' + sw)
      }
    }
    console.log('PASS  功能诊断、分群视觉与召回、队列独立保存和移动端布局')
    const shots = process.env.WECHAT_UI_PREVIEW_DIR
    async function preview(name, locator) {
      if (!shots) return
      fs.mkdirSync(shots, { recursive: true })
      await page.locator('.toast').first().waitFor({ state: 'hidden', timeout: 10000 })
      await locator.evaluate((el) => el.scrollIntoView({ block: 'center' }))
      await locator.screenshot({ path: path.join(shots, name + '.png'), animations: 'disabled' })
    }
    await click('原图与视觉')
    const num = (name) => page.getByRole('spinbutton', { name, exact: true })
    const sw = (name) => page.getByRole('switch', { name: new RegExp('^' + name) })
    assert.equal(await num('分析图最长边').inputValue(), '640')
    await num('分析图最长边').fill('2049')
    assert.ok(await page.getByRole('button', { name: '保存本群设置' }).isDisabled())
    await click('多群调度')
    await page.getByText(/设为 384 至 2048/).waitFor()
    await page.locator('.dx-stats').getByText('等候补图').waitFor()
    await sw('独立群窗口监听').uncheck()
    await sw('记录消息处理过程').uncheck()
    await click('原图与视觉')
    await num('分析图最长边').fill('960')
    await num('原图重试次数').fill('0')
    await num('看图追问时长').fill('900')
    await num('图文合并等待').fill('4200')
    await page.getByRole('slider', { name: '图文合并等待滑块' }).press('ArrowRight')
    await sw('自然看图回复').uncheck()
    await click('保存本群设置')
    await page.waitForFunction(
      () =>
        document.querySelector('.dx footer')?.innerText.includes('乙群') &&
        document.querySelector('.dx footer .primary')?.disabled,
    )
    assert.deepEqual(patch, {
      chat: '乙群',
      expected: {},
      settings: {
        window_monitor: false,
        trace_enabled: false,
        image_max_edge: 960,
        image_capture_retries: 0,
        image_followup_seconds: 900,
        image_merge_ms: 4201,
        image_casual: false,
      },
    })
    assert.equal(await num('原图重试次数').inputValue(), '0')
    await page.getByLabel('诊断群组').selectOption('甲群')
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('甲群'))
    assert.equal(await num('原图重试次数').inputValue(), '3')
    await page.setViewportSize({ width: 1440, height: 1450 })
    await preview('trace-settings', page.locator('.dx'))
    await page.getByLabel('诊断群组').selectOption('乙群')
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('乙群'))
    const previousSettings = patch.settings
    const save = page.getByRole('button', { name: '保存本群设置' })
    const setRange = async (label, min, max, initial, next) => {
      const field = num(label)
      assert.equal(await field.inputValue(), String(initial))
      assert.equal(await field.getAttribute('min'), String(min))
      assert.equal(await field.getAttribute('max'), String(max))
      await field.fill(String(max + 1))
      assert.ok(await save.isDisabled(), 'overflow should block ' + label)
      await field.fill(String(next))
      assert.ok(!(await save.isDisabled()), 'expected valid ' + label)
    }
    await setRange('提问后等图', 1000, 30000, 12000, 20000)
    await setRange('迟到图片配对时限', 5, 120, 30, 60)
    await click('多群调度')
    assert.ok(await sw('群窗口隔离').isChecked())
    await sw('群窗口隔离').uncheck()
    await setRange('群窗口重试间隔', 5, 120, 15, 25)
    await setRange('跨来源去重时长', 3, 90, 30, 18)
    await click('在线与补收')
    await setRange('历史核验页数', 1, 8, 3, 1)
    await click('接话习惯')
    assert.ok(await sw('自然参与群聊').isChecked())
    const topicPanel = page.locator('.dx-topic')
    const topicGroup = topicPanel.getByRole('group', { name: '跟话题', exact: true })
    const topicChoice = (name) => topicGroup.getByRole('button', { name, exact: true })
    const topicStatus = topicPanel.locator('.dx-topic-status')
    const sources = topicPanel.getByRole('group', { name: '跟话题的消息类型' })
    const source = (name) => sources.getByRole('switch', { name, exact: true })
    const pair = sw('参与两位群友的公开讨论')
    const openSettings = async (label) => {
      const summary = page.locator('.dx-habits summary').filter({ hasText: label })
      if (!(await summary.evaluate((el) => el.parentElement.open))) await summary.click()
    }
    assert.equal(await topicChoice('关闭').getAttribute('aria-pressed'), 'true')
    assert.equal(await num('跟话题间隔').count(), 0)
    assert.equal(await sources.count(), 0)
    assert.equal(await pair.count(), 0)
    await topicChoice('仅观察').click()
    await topicPanel.getByText(/只记录哪些闲聊/).waitFor()
    const panel = page.locator('.dx-insights')
    const review = panel.locator('.dx-review')
    const history = panel.getByLabel('查看接话记录')
    await review.getByText('仅观察 · 未发送').waitFor()
    await preview('habits-insights-desktop', page.locator('.dx'))
    await page.setViewportSize({ width: 390, height: 2300 })
    await preview('habits-insights-phone', page.locator('.dx'))
    await page.setViewportSize({ width: 1440, height: 1450 })
    assert.match(await review.innerText(), /值得接话/)
    assert.match(await panel.innerText(), /手动 0 项 · 学习 1 项/)
    assert.match(await review.innerText(), /赶上晴天/)
    assert.doesNotMatch(await panel.innerText(), /不展示此昵称/)
    assert.match(await history.locator('option').first().innerText(), /15:15:38.*文章.*城市观星/)
    assert.match(await review.innerText(), /动态门槛 71%/)
    await review.getByText('查看判断依据').click()
    assert.match(await review.innerText(), /兴趣契合 -6 点.*近期发言占比 \+2 点/)
    assert.match(await review.innerText(), /打扰风险\s*0%/)
    for (const [id, label] of [['5', '已确认发送'], ['4', '发送结果待核实'], ['2', '等待投递确认']]) {
      await history.selectOption(id)
      await review.getByText(label).waitFor()
    }
    assert.match(await review.innerText(), /未能读取本群兴趣画像/)
    await history.selectOption('7')
    assert.match(await review.innerText(), /历史把握 68%.*未记录门槛与判断详情/)
    assert.doesNotMatch(await review.innerText(), /动态门槛|固定门槛/)
    await history.selectOption('3')
    assert.match(await review.innerText(), /已达到本群上限/)
    assert.doesNotMatch(await review.innerText(), /门槛|接话把握|候选句/)
    await history.selectOption('1')
    assert.doesNotMatch(await review.innerText(), /定向内容不可见/)
    await history.selectOption('')
    await sw('记录候选句').uncheck()
    assert.doesNotMatch(await review.innerText(), /候选句|赶上晴天/)
    await sw('记录候选句').check()
    await panel.getByRole('button', { name: '天文观测加入偏好' }).click()
    assert.equal(await page.getByLabel('偏好话题').inputValue(), '天文观测')
    assert.ok(await panel.getByRole('button', { name: '天文观测已加入偏好' }).isDisabled())
    insightsWrongChat = true
    await click('刷新判断')
    await panel.getByText(/刷新失败/).waitFor()
    assert.match(await review.innerText(), /城市观星/)
    insightsWrongChat = false
    await click('刷新判断')
    await panel.getByText(/刷新失败/).waitFor({ state: 'hidden' })
    await topicPanel.getByText('调整积极度与门槛').click()
    await panel.getByText('调整学习范围').click()
    await setRange('接话积极度', 0, 100, 65, 79)
    await setRange('兴趣权重', 0, 25, 10, 0)
    await setRange('门槛下限', 50, 95, 60, 56)
    await setRange('门槛上限', 50, 95, 90, 92)
    await setRange('学习天数', 1, 30, 7, 18)
    await setRange('最少提及', 2, 10, 2, 3)
    await num('门槛下限').fill('93')
    assert.ok(await save.isDisabled())
    await click('多群调度')
    await click('前往接话习惯修正')
    await page.waitForFunction(() => document.activeElement?.id === 'dx-topic_floor_pct')
    await num('门槛下限').fill('56')
    await panel.getByText('调整学习范围').click()
    await review.getByText('查看判断依据').click()
    assert.match(await topicStatus.innerText(), /氛围判断、语义判断、微信原生引用/)
    assert.match(await topicPanel.innerText(), /必须用微信原生引用/)
    assert.match(await topicPanel.innerText(), /已核实的内容.*折叠预览/)
    assert.ok(await pair.isChecked())
    await pair.uncheck()
    for (const name of ['文字', '图片', '文章', '折叠消息']) {
      assert.ok(await source(name).isChecked())
      await source(name).uncheck()
    }
    assert.match(await topicStatus.innerText(), /至少一种消息类型/)
    await source('文字').check()
    assert.doesNotMatch(await topicStatus.innerText(), /至少一种消息类型/)
    await openSettings('节奏与置信度')
    await setRange('话题回看时长', 60, 900, 300, 420)
    await setRange('最低置信度', 50, 95, 75, 89)
    await setRange('跟话题间隔', 5, 60, 10, 15)
    await setRange('每小时上限', 1, 5, 5, 3)
    await setRange('同话题间隔', 10, 120, 30, 45)
    for (const width of [320, 390, 1130, 1440]) {
      await page.setViewportSize({ width, height: 1450 })
      assert.ok(await topicPanel.evaluate((el) => el.scrollWidth <= el.clientWidth + 1))
      assert.ok(await panel.evaluate((el) => el.scrollWidth <= el.clientWidth + 1))
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1))
      if (width === 390 || width === 1440) await preview('topic-' + width, topicPanel)
      if (width === 390 || width === 1440) await preview('insights-' + width, panel)
    }
    await openSettings('微信原生引用')
    assert.ok(await sw('看图提问优先引用').isChecked())
    assert.ok(!(await sw('@ 本人优先引用').isChecked()))
    const topics = page.getByRole('textbox', { name: '偏好话题' })
    const words = '徒步、摄影，旅行;天文\n文学'
    await topics.fill('🌿'.repeat(160))
    assert.ok(!(await save.isDisabled()))
    await topics.fill('🌿'.repeat(161))
    assert.ok(await save.isDisabled())
    await click('多群调度')
    await click('前往接话习惯修正')
    await page.waitForFunction(() => document.activeElement?.id === 'dx-topic_interest')
    await topics.fill(words)
    await openSettings('公开提问评分')
    await openSettings('微信原生引用')
    await openSettings('明确 @ 本人的重试')
    await setRange('兴趣加分', 0, 30, 12, 16)
    await setRange('已获答复减分', 0, 40, 20, 35)
    await setRange('安静时长', 5, 240, 30, 50)
    await setRange('安静加分', 0, 20, 8, 0)
    await sw('@ 本人优先引用').check()
    await sw('看图提问优先引用').uncheck()
    await setRange('@ 本人重试上限', 0, 3, 2, 0)
    await setRange('重试有效期', 5, 180, 45, 120)
    await sw('自然参与群聊').uncheck()
    await page.getByLabel('诊断群组').selectOption('甲群')
    assert.equal(await page.getByLabel('诊断群组').inputValue(), '乙群', 'dismissed unsaved changes dialog')
    await save.click()
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('乙群'))
    assert.deepEqual(patch, {
      chat: '乙群',
      expected: previousSettings,
      settings: {
        image_question_wait_ms: 20000,
        image_late_seconds: 60,
        room_isolation: false,
        room_recovery_seconds: 25,
        feed_dedup_seconds: 18,
        recovery_pages: 1,
        topic_mode: 'observe',
        topic_gap_minutes: 15,
        topic_hourly_limit: 3,
        topic_repeat_minutes: 45,
        topic_window_seconds: 420,
        topic_confidence_pct: 89,
        topic_activity_pct: 79,
        topic_floor_pct: 56,
        topic_ceiling_pct: 92,
        topic_interest_weight: 0,
        topic_profile_days: 18,
        topic_learn_min: 3,
        topic_pair_enabled: false,
        topic_image_enabled: false,
        topic_article_enabled: false,
        topic_folded_enabled: false,
        topic_interest: words,
        interest_bonus: 16,
        answered_penalty: 35,
        quiet_minutes: 50,
        quiet_bonus: 0,
        quote_direct: true,
        quote_image: false,
        direct_retry_limit: 0,
        direct_retry_seconds: 120,
        natural_chat: false,
      },
    })
    await page.getByLabel('诊断群组').selectOption('甲群')
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('甲群'))
    assert.equal(await topics.inputValue(), '')
    await panel.getByText(/本群暂无接话判断/).waitFor()
    assert.doesNotMatch(await panel.innerText(), /城市观星|天文观测|候选句/)
    assert.ok(await sw('自然参与群聊').isChecked())
    assert.equal(await topicChoice('关闭').getAttribute('aria-pressed'), 'true')
    await topicChoice('低频接话').click()
    assert.match(await topicStatus.innerText(), /均已开启/)
    assert.match(await topicPanel.innerText(), /每小时最多 2 次/)
    assert.match(await topicPanel.innerText(), /不会定时主动发言/)
    assert.match(await topicPanel.innerText(), /没人发新消息/)
    assert.ok(await pair.isChecked())
    assert.ok(await source('图片').isChecked())
    await openSettings('节奏与置信度')
    assert.equal(await num('话题回看时长').inputValue(), '300')
    assert.equal(await num('最低置信度').inputValue(), '75')
    assert.equal(await num('每小时上限').inputValue(), '5')
    await preview('habits-following', page.locator('.dx-habits'))
    await click('撤销')
    await openSettings('公开提问评分')
    assert.equal(await num('安静加分').inputValue(), '8')
    await preview('habits-desktop', page.locator('.dx'))
    await page.setViewportSize({ width: 390, height: 2100 })
    await preview('habits-phone', page.locator('.dx'))
    await page.setViewportSize({ width: 1440, height: 1450 })
    await page.getByLabel('诊断群组').selectOption('乙群')
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('乙群'))
    await openSettings('公开提问评分')
    await openSettings('节奏与置信度')
    assert.equal(await num('安静加分').inputValue(), '0')
    assert.equal(await topics.inputValue(), words)
    assert.ok(!(await sw('自然参与群聊').isChecked()))
    assert.equal(await topicChoice('仅观察').getAttribute('aria-pressed'), 'true')
    assert.equal(await num('每小时上限').inputValue(), '3')
    assert.equal(await num('话题回看时长').inputValue(), '420')
    assert.equal(await num('最低置信度').inputValue(), '89')
    assert.ok(!(await pair.isChecked()))
    assert.ok(!(await source('折叠消息').isChecked()))
    assert.match(await topicStatus.innerText(), /自然参与群聊/)
    const saveTopicMode = async (choice, mode) => {
      await topicChoice(choice).click()
      await save.click()
      await page.waitForFunction(
        () =>
          document.querySelector('.dx footer')?.innerText.includes('乙群') &&
          document.querySelector('.dx footer .primary')?.disabled,
      )
      assert.deepEqual(patch.settings, { topic_mode: mode })
      assert.equal(await topicChoice(choice).getAttribute('aria-pressed'), 'true')
    }
    await saveTopicMode('低频接话', 'auto')
    await topicPanel.getByText('调整积极度与门槛').click()
    await panel.getByText('调整学习范围').click()
    assert.equal(await num('兴趣权重').inputValue(), '0')
    assert.equal(await num('学习天数').inputValue(), '18')
    await num('门槛下限').fill('94')
    await num('最少提及').fill('1')
    assert.ok(await save.isDisabled())
    await sw('动态接话意愿').uncheck()
    await sw('自动学习本群兴趣').uncheck()
    await sw('记录候选句').uncheck()
    await save.click()
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('乙群'))
    assert.deepEqual(patch.settings, { topic_dynamic_enabled: false, topic_learn_enabled: false, topic_preview_enabled: false })
    await review.getByText('仅观察 · 未发送').waitFor()
    assert.doesNotMatch(await panel.innerText(), /候选句|赶上晴天|天文观测/)
    console.log('PASS  动态门槛、候选与投递分离、兴趣学习、跨群隔离、九项分群配置与刷新失败恢复')
    await source('图片').check()
    await pair.check()
    await openSettings('节奏与置信度')
    await num('最低置信度').fill('49')
    await num('同话题间隔').fill('9')
    assert.ok(await save.isDisabled())
    await saveTopicMode('关闭', 'off')
    await topicChoice('仅观察').click()
    await openSettings('节奏与置信度')
    assert.equal(await num('同话题间隔').inputValue(), '45')
    assert.equal(await num('最低置信度').inputValue(), '89')
    assert.ok(!(await source('图片').isChecked()))
    assert.ok(!(await pair.isChecked()))
    await click('撤销')
    console.log('PASS  跟话题三种模式、消息类型、两人讨论、回看与置信度、旧限额、引用与分群保存')
    await openSettings('明确 @ 本人的重试')
    await num('重试有效期').fill('')
    assert.ok(await save.isDisabled())
    await click('撤销')
    assert.equal(await num('重试有效期').inputValue(), '120')
    console.log('PASS  16 项独立参数、跨页校验、恢复默认值、切群保护和未提交重试设置')
    await click('连续对话')
    assert.ok(await sw('连续对话保护').isChecked())
    const newSwitches = ['连续对话保护', '语义判断短追问', '自然短答', '记录疑似漏回']
    for (const label of newSwitches) await sw(label).uncheck()
    await setRange('连续对话保护时间', 10, 300, 120, 75)
    await setRange('回复超时提醒', 5, 180, 45, 80)
    await setRange('慢识别提醒', 2, 60, 10, 15)
    await click('调整识别速度 →')
    await sw('看图提问优先').uncheck()
    await sw('简单图片快速识别').uncheck()
    await setRange('快速识别输出上限', 32, 160, 64, 56)
    await setRange('看图回复等待上限', 5, 90, 45, 60)
    await page.getByText(/等待上限已达到/).waitFor()
    await num('看图回复等待上限').fill('99')
    await click('引擎与提示词')
    await click('前往原图与视觉修正')
    await page.waitForFunction(() => document.activeElement?.id === 'dx-vision_wait_seconds')
    await num('看图回复等待上限').fill('35')
    await click('长期记忆')
    await setRange('记忆读取重试次数', 0, 3, 2, 0)
    await setRange('记忆重试间隔', 20, 300, 80, 120)
    await setRange('近期图片数量', 1, 8, 3, 5)
    await save.click()
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('乙群'))
    assert.deepEqual(patch.settings, {
      continuity_guard: false,
      semantic_followup: false,
      casual_brevity: false,
      missed_alerts: false,
      continuity_seconds: 75,
      reply_alert_seconds: 80,
      vision_slow_seconds: 15,
      vision_fast: false,
      vision_priority: false,
      vision_fast_tokens: 56,
      vision_wait_seconds: 35,
      recall_retries: 0,
      recall_retry_ms: 120,
      image_context_limit: 5,
    })
    await page.getByLabel('诊断群组').selectOption('甲群')
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('甲群'))
    assert.equal(await num('近期图片数量').inputValue(), '3')
    await click('连续对话')
    for (const label of newSwitches) assert.ok(await sw(label).isChecked())
    assert.equal(await num('连续对话保护时间').inputValue(), '120')
    await preview('ui19-continuity', page.locator('.dx'))
    await click('原图与视觉')
    await click('速度与优先级')
    assert.ok(await sw('简单图片快速识别').isChecked())
    assert.ok(await sw('看图提问优先').isChecked())
    await preview('ui19-vision', page.locator('.dx'))
    await page.getByLabel('诊断群组').selectOption('乙群')
    await page.waitForFunction(() => document.querySelector('.dx footer')?.innerText.includes('乙群'))
    assert.equal(await num('看图回复等待上限').inputValue(), '35')
    await click('连续对话')
    assert.equal(await num('连续对话保护时间').inputValue(), '75')
    console.log('PASS  连续对话、视觉速度、记忆读取与诊断提醒共 14 项设置，分群保存并跨分区定位校验')
    await click('消息处理追踪')
    const board = page.locator('.trace-page')
    const list = board.getByRole('list', { name: '事件列表' })
    const timeline = board.getByRole('list', { name: '同一追踪的阶段' })
    await list.getByText('投递前发现草稿，已停止').waitFor()
    assert.equal(await list.locator('li').count(), 3, 'no trace id must remain ungrouped')
    await click('逐条事件')
    await list.getByText('完成图片分析').waitFor()
    assert.equal(traceChats.at(-1), '乙群')
    assert.doesNotMatch(await board.innerText(), /仅甲群可见的阶段|正在打开独立群窗口/)
    assert.equal(await timeline.locator('li').count(), 4)
    assert.match(await timeline.innerText(), /接收到图片[\s\S]*图片分析[\s\S]*生成回复[\s\S]*微信投递/)
    assert.match(await timeline.innerText(), /1.62 秒/)
    assert.match(await timeline.innerText(), /15:16:18/)
    await list.getByText('已核对群窗口').click()
    assert.equal(await timeline.locator('li').count(), 1)
    await board.getByText('错误 1', { exact: true }).click()
    assert.equal(await list.locator('li').count(), 1)
    await page.getByLabel('处理阶段').selectOption('vision')
    await click('清除筛选')
    await page.getByLabel('追踪群聊').selectOption('')
    await list.getByText('仅甲群可见的阶段').waitFor()
    assert.equal(traceChats.at(-1), null)
    assert.equal(await timeline.locator('li').count(), 4)
    await page.getByLabel('处理结果').selectOption('wait')
    assert.equal(await list.locator('li').count(), 1)
    await page.getByLabel('处理结果').selectOption('')
    await preview('traces-desktop', board)
    for (const width of [320, 360, 390, 768, 1090, 1180, 1440]) {
      await page.setViewportSize({ width, height: 1900 })
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
        'trace overflow ' + width,
      )
      if (width === 390) await preview('traces-phone', board)
    }
    await board.getByLabel('每 5 秒刷新').uncheck()
    traceFailure = true
    await click('刷新追踪')
    await board.getByText(/暂时无法读取事件/).waitFor()
    assert.ok(await list.getByText('接收到图片').isVisible())
    traceFailure = false
    await board.getByRole('button', { name: '重试' }).click()
    await board.getByText(/暂时无法读取事件/).waitFor({ state: 'hidden' })
    await list.getByText('完成图片分析').click()
    await board.getByText('检查本群设置').click()
    await num('原图重试次数').waitFor()
    assert.equal(await page.getByLabel('诊断群组').inputValue(), '乙群')
    await click('消息处理追踪')
    await list.getByText('投递前发现草稿，已停止').click()
    await board.getByText('检查本群设置').click()
    await topics.waitFor()
    assert.equal(await topics.inputValue(), words)
    await menu('logs')
    await page.locator('.hist-actions').getByText('消息处理追踪').click()
    await list.getByText('仅甲群可见的阶段').waitFor()
    console.log('PASS  消息追踪入口、分群参数、范围限制、跨群隔离、耗时、刷新重试和手机布局')
    const latest = [
      { stage: 'delivery', status: 'ok', detail: '微信已回显原生引用和正文', elapsed_ms: 840,
        meta: { confirmed_by: 'native_quote_echo', quote_target: '小林' } },
      { stage: 'reply', status: 'ok', detail: '已生成看图回复', elapsed_ms: 1280 },
      { stage: 'decision', status: 'ok', detail: '已确认同一成员的看图追问', elapsed_ms: 410,
        meta: { lane: 'passive', followup: true, session_state: 'engaged', image_request: true,
          session_reason: '同一位群友接着补发了图片。', reason: '沿用上一轮对话，等待本图分析结果。',
          recall_count: 2, recall_sources: ['dialogue', 'image'], decision_seq: 112, score: 0, threshold: 38,
          skill_id: 'image-understanding', skill_status: 'success' } },
      { stage: 'audit', status: 'warn', code: 'vision_slow', detail: '图片识别耗时超过本群提醒时长', elapsed_ms: 11200 },
      { stage: 'vision', status: 'ok', detail: '完成识别并写入记忆', elapsed_ms: 11200 },
      { stage: 'merge', status: 'ok', detail: '已合并同一位群友的图文', elapsed_ms: 990 },
      { stage: 'receive', status: 'ok', detail: '接收图文提问', elapsed_ms: 0 },
      { stage: 'audit', status: 'warn', code: 'image_unanswered', detail: '图片未回复，请核对处理状态' },
      { stage: 'audit', status: 'warn', code: 'followup_skipped', detail: '追问被跳过，请检查本轮判定' },
      { stage: 'decision', status: 'skip', detail: '本轮未触发回复', meta: { reason: '未达到本群门槛' } },
      { stage: 'audit', status: 'warn', code: 'recall_failed', detail: '未能读取本群记忆' },
      { stage: 'recall', status: 'error', detail: '索引繁忙，本轮继续接话' },
    ].map((row, i) => ({
      id: 24 - i,
      at: new Date(Date.parse('2026-12-29T07:17:00Z') - i * 2600).toISOString(),
      chat: '乙群',
      sender: '小林',
      trace_id: i <= 6 ? 'round-5' : i < 10 ? 'round-4' : 'round-3',
      elapsed_ms: 0,
      ...row,
    }))
    allEvents.unshift(...latest)
    await click('刷新追踪')
    const facts = board.getByLabel('判断依据与回显')
    await facts.getByText(/被动回复.*连续追问/).waitFor()
    assert.match(await facts.innerText(), /0 \/ 38/)
    assert.match(await facts.innerText(), /历史对话、图片描述/)
    assert.match(await facts.innerText(), /引用已回显 · 小林/)
    assert.match(await facts.innerText(), /15.6 秒/)
    assert.equal(await timeline.locator('li').count(), 7)
    assert.equal(await board.getByRole('link', { name: /第 112 次决策/ }).getAttribute('href'),
      '#automation?chat=' + encodeURIComponent('乙群') + '&decision=112')
    await preview('ui19-traces', board)
    for (const width of [320, 390, 768, 1180, 1440]) {
      await page.setViewportSize({ width, height: 980 })
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), 'trace details overflow ' + width)
    }
    await board.locator('.tr-detail summary').click()
    assert.ok(!await timeline.isVisible())
    await board.locator('.tr-detail summary').click()
    await board.getByRole('button', {name: /疑似漏回.*1/}).click()
    assert.equal(await list.locator('li').count(), 1, 'multiple audit flags for one trace count once')
    assert.equal(await timeline.locator('li').count(), 3)
    await board.getByRole('button', {name: /记忆异常.*1/}).click()
    assert.equal(await timeline.locator('li').count(), 2)
    await board.getByRole('button', {name: /识图偏慢.*1/}).click()
    await board.getByText('检查本群设置').click()
    await num('看图回复等待上限').waitFor()
    assert.equal(await page.getByLabel('诊断群组').inputValue(), '乙群')
    await click('连续对话')
    await click('查看本群提醒 ↗')
    await timeline.getByText('图片识别耗时超过本群提醒时长').waitFor()
    assert.equal(await page.getByLabel('处理阶段').inputValue(), 'audit')
    assert.equal(await list.locator('li').count(), 3)
    console.log('PASS  追踪按群与编号合并，疑似漏回、慢识别、记忆提醒、微信引用与判定详情')
    assert.deepEqual(errors, [])
    console.log('PASS  慢网下即时导航、分区读取、写后失效、失败重试、同名群隔离、原图归属与提取结果')
    await require('./history-sync.cjs')(browser)
  } finally {
    barriers.forEach((gate) => gate.release())
    await browser.close()
  }
}

main().catch((e) => {
  console.error(e)
  process.exitCode = 1
})
