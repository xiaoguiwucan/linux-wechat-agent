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
            { chat: '甲群', mode: 'auto' },
            { chat: '乙群', mode: 'auto' },
          ],
        })
      if (name === '/v1/diagnostics') {
        const chat = url.searchParams.get('chat')
        const expected = patch?.chat === chat ? patch.settings : {}
        return json({
          chat,
          version: '0.16.0',
          mode: 'auto',
          expected,
          settings: {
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
          monitor: { status: '已开启', async: { phase: 'idle', queued: 0 } },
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
    for (const width of [360, 1440]) {
      await page.setViewportSize({ width, height: 800 })
      for (const name of ['原图与视觉', '长期记忆', '多群调度', '在线与补收', '诊断总览']) {
        await click(name)
        const sw = await page.evaluate(() => document.documentElement.scrollWidth)
        assert.ok(sw <= width + 1, name + ' overflows ' + width + ' => ' + sw)
      }
    }
    console.log('PASS  功能诊断、分群视觉与召回、队列独立保存和移动端布局')
    assert.deepEqual(errors, [])
    console.log('PASS  慢网下即时导航、分区读取、写后失效、失败重试、同名群隔离、原图归属与提取结果')
  } finally {
    barriers.forEach((gate) => gate.release())
    await browser.close()
  }
}

main().catch((e) => {
  console.error(e)
  process.exitCode = 1
})
