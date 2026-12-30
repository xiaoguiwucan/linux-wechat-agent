// Run with node tests/admin.cjs against an existing production build.
// The browser is offline. Requests are fulfilled here or rejected, never forwarded.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { chromium } = require('playwright')

const root = path.resolve(__dirname, '../build')
const origin = 'https://admin.invalid'
const active = {
  id: 'main',
  name: '主配置',
  model: 'alpha',
  base_url: 'https://a.invalid/v1',
  active: true,
  configured: true,
  temperature: 0.5,
  context_window: 32000,
  max_tokens: 512,
  timeout_seconds: 15,
  health_check_enabled: false,
  health_check_interval_seconds: 120,
}
const backup = {
  ...active,
  id: 'backup',
  name: '备用配置',
  model: 'beta',
  base_url: 'https://b.invalid/v1',
  active: false,
}
const skills = [
  ['web-search', { tavily_api_key_configured: true, tavily_search_max_results: 5 }],
  ['official-account-reader', { fetch_title_enabled: true, cache_hours: 168 }],
  [
    'image-understanding',
    {
      base_url: 'https://a.invalid/v1',
      model: 'vision',
      api_key_configured: true,
      api_key_tail: 'fixture-only',
      auto_retry_failed_hours: 0,
      auto_analyze_chats: ['mock@chatroom'],
    },
  ],
  ['meme-sender', { probability: 0.154, page: 1, num: 40, api_url: 'https://images.invalid' }],
].map(([id, data]) => ({
  name: id,
  skill_id: id,
  enabled: true,
  source: 'builtin',
  config: { enabled: true, ...data },
  permissions: id === 'meme-sender' ? ['send_image'] : ['send_text'],
}))

async function main() {
  assert.ok(fs.existsSync(path.join(root, 'index.html')), '需要已有的 UI build 目录')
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
    const ctx = await browser.newContext({ serviceWorkers: 'block', offline: true })
    const errors = [],
      calls = []
    let mode = 'normal',
      confirm = true
    const notificationWrites = []
    const guard = {
      enabled: true,
      notify_enabled: true,
      recovery_notify_enabled: true,
      notify_repeat_minutes: 10,
      notify_template: '模拟提醒',
      notify_channel: 'generic_webhook',
      notify_webhook_configured: true,
      notify_target: 'fixture',
      notify_token_configured: true,
    }
    const guardState = {
      enabled: true,
      phase: 'qr_required',
      effective_channel: 'generic_webhook',
      notify_configured: true,
      reason: '请在桌面上扫码',
      last_notify_kind: 'offline',
      last_notify_result: { ok: false, reason: '连接未确认' },
      events: Array.from({ length: 24 }, (_, i) => ({
        at: new Date(1700000000000 - i * 60000).toISOString(),
        kind: 'offline',
        ok: i > 0,
        external: false,
        text: '模拟守护事件 ' + i,
        reason: i > 0 ? '已记录' : '连接未确认',
      })),
    }
    const catalog = () => ({ active_id: 'main', profiles: mode === 'missing' ? [active] : [active, backup] })
    await ctx.route('**/*', async (route) => {
      const req = route.request(),
        url = new URL(req.url()),
        key = req.method() + ' ' + url.pathname
      const deny = () => {
        errors.push('Unexpected request ' + key)
        return route.abort('blockedbyclient')
      }
      if (url.origin !== origin || url.search) return deny()
      if (
        req.method() === 'GET' &&
        /^\/(?:mark\.svg|assets\/[\w.-]+\.(?:js|css|svg|woff2?))?$/.test(url.pathname)
      ) {
        return route.fulfill({
          path: path.join(root, url.pathname === '/' ? 'index.html' : url.pathname.slice(1)),
        })
      }
      const json = (value) => route.fulfill({ json: value })
      if (key === 'GET /v1/live') return json({ sessions: [], messages: [], logged_in: false, active: '' })
      if (key === 'GET /v1/overview')
        return json({ models: catalog(), archive: {}, deliveries: { items: [] } })
      if (key === 'GET /v1/models') return json(catalog())
      if (key === 'GET /api/skills') return json({ skills, runs: [] })
      const body = req.method() === 'POST' ? req.postDataJSON() : null
      if (key === 'GET /api/status-lite') return json({ config: { login_guard: guard } })
      if (key === 'GET /api/login-guard/state') return json({ login_guard: guardState })
      if (key === 'GET /api/clawbot/status')
        return json({ clawbot: { exists: false, running: false, bots: [] } })
      if (
        key === 'POST /api/config' &&
        body._save_source === 'notifications' &&
        body.login_guard?.notify_channel === 'local'
      ) {
        notificationWrites.push(body)
        Object.assign(guard, {
          notify_channel: 'local',
          notify_webhook_configured: false,
          notify_target: '',
          notify_token_configured: false,
        })
        Object.assign(guardState, { effective_channel: 'local', notify_configured: false })
        return json({ config: { login_guard: guard } })
      }
      calls.push([key, body])
      if (key === 'GET /api/models')
        return json({ models: ['alpha', 'gamma', 'gamma', null], elapsed_ms: 10 })
      if (key === 'POST /api/check-llm') {
        if (mode === 'error') return json({ ok: false, error: 'fixture-only' })
        return json({
          ok: true,
          profile_id: mode === 'wrong' ? 'wrong' : body.profile_id,
          model: body.profile_id === 'backup' ? 'beta' : 'alpha',
          elapsed_ms: 55,
          message: 'fixture-only',
          checked_epoch: 1700000000,
        })
      }
      if (key === 'POST /api/skills/config') {
        const skill = skills.find((s) => s.skill_id === body.skill_id)
        if (!skill) return deny()
        Object.assign(skill.config, body.config)
        return json({ ok: true, skill })
      }
      if (key === 'POST /api/skills/test' || key === 'POST /api/skills/run')
        return json({ ok: true, summary: '模拟输出', sent: false })
      return deny()
    })
    if (ctx.routeWebSocket)
      await ctx.routeWebSocket('**/*', (socket) => {
        errors.push('Unexpected websocket')
        return socket.close()
      })
    const page = await ctx.newPage()
    page.setDefaultTimeout(5500)
    page.on('pageerror', (e) => errors.push(e.message))
    page.on('dialog', (d) => (confirm ? d.accept() : d.dismiss()))
    const button = (name) => page.getByRole('button', { name, exact: true })
    const click = (name) => button(name).click()
    const visible = (text) => page.getByText(text).first().waitFor()
    const expectCalls = (...expected) => assert.deepEqual(calls.splice(0), expected)

    await page.goto(origin + '/#models')
    await button('获取远端模型').waitFor()
    expectCalls()
    await click('获取远端模型')
    await visible(/可选模型 2/)
    expectCalls(['GET /api/models', null])
    await page.getByLabel('远端模型 ID').selectOption('gamma')
    assert.ok(await button('立即探测').isDisabled())
    await click('取消')
    await page.getByTitle('编辑 备用配置').click()
    assert.ok(await button('获取远端模型').isDisabled())
    const probe = ['POST /api/check-llm', { profile_id: 'backup' }]
    for (const [state, result] of [
      ['normal', /连接正常 · 55 ms/],
      ['missing', /配置已变化/],
      ['wrong', /配置已变化/],
      ['error', /未能确认模型健康状态/],
    ]) {
      mode = state
      await click('立即探测')
      await visible(result)
      assert.ok(!(await page.locator('body').textContent()).includes('fixture-only'))
      if (mode === 'missing') expectCalls()
      else expectCalls(probe)
    }
    mode = 'normal'

    await page.goto(origin + '/#skills')
    const field = (name) => page.locator('.ss-field').filter({ hasText: name }).locator('input').first()
    const tab = (name) => page.getByRole('tab', { name, exact: true }).click()
    const idle = () => page.waitForFunction(() => !document.querySelector('.ss-editor[disabled], .ss-spin'))
    const select = (name) => page.locator('.ss-item-main').filter({ hasText: name }).click()
    for (const [name, key, value, id, config] of [
      ['联网搜索', '结果数量', '7', 'web-search', { tavily_search_max_results: 7 }],
      ['公众号文章识别', '缓存时长', '0', 'official-account-reader', { cache_hours: 0 }],
      ['表情包', '页码', '2', 'meme-sender', { page: 2 }],
      ['图片理解', '缓存（小时）', '0', 'image-understanding', { cache_hours: 0 }],
    ]) {
      await select(name)
      await field(key).fill(value)
      await click('保存配置')
      await idle()
      expectCalls(['POST /api/skills/config', { skill_id: id, config }])
    }
    await field('接口地址').fill('https://different.invalid/v1')
    await click('保存配置')
    await visible(/重新填写密钥/)
    expectCalls()
    await click('撤销')
    await tab('测试')
    assert.equal(await button('运行并发送').count(), 0)
    const upload = page.locator('.ss-test input[type=file]')
    await upload.setInputFiles({ name: 'example.png', mimeType: 'image/png', buffer: Buffer.from('example') })
    await click('试运行（不发送）')
    await idle()
    expectCalls([
      'POST /api/skills/test',
      {
        skill_id: 'image-understanding',
        text: '',
        send: false,
        confirm_action: false,
        image_upload: {
          filename: 'example.png',
          mime_type: 'image/png',
          data: 'data:image/png;base64,ZXhhbXBsZQ==',
        },
      },
    ])
    const choose = (id) => page.locator('.ss-test select').selectOption(id)
    await choose('meme-sender')
    await page.locator('.ss-test textarea').fill('笑话')
    await field('目标会话标识').fill('mock@chatroom')
    await field('目标会话显示名').fill('模拟群')
    const meme = { skill_id: 'meme-sender', text: '笑话', keyword: '笑话' }
    await click('试运行（不发送）')
    await idle()
    expectCalls(['POST /api/skills/test', { ...meme, send: false, confirm_action: false }])
    confirm = false
    await click('运行并发送')
    expectCalls()
    confirm = true
    await click('运行并发送')
    await visible(/未收到发送确认/)
    expectCalls([
      'POST /api/skills/run',
      {
        ...meme,
        send: true,
        confirm_action: true,
        chat_username: 'mock@chatroom',
        chat_display_name: '模拟群',
      },
    ])
    await idle()
    await choose('image-understanding')
    assert.equal(await upload.inputValue(), '')
    await choose('meme-sender')
    assert.equal(await field('目标会话标识').inputValue(), '')
    expectCalls()
    await page.goto(origin + '/#notifications')
    await visible('需要扫码')
    await visible('请在桌面上扫码')
    const history = page.getByRole('region', { name: '守护提醒记录' })
    const events = history.getByRole('listitem')
    assert.equal(await events.count(), 4)
    await click('查看全部 24 条')
    assert.equal(await events.count(), 24)
    await visible('模拟守护事件 23')
    await click('收起记录')
    const draft = page.locator('.nt-page textarea')
    await draft.fill('待保存提醒')
    guardState.phase = 'online'
    guardState.reason = '已恢复'
    await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
    await visible('微信在线')
    assert.equal(await draft.inputValue(), '待保存提醒', '刷新守护状态保留文案草稿')
    await click('还原')
    await click('仅站内')
    await click('设为仅站内')
    await visible(/清空已保存的通知地址、令牌和接收目标/)
    await page.getByRole('dialog').getByRole('button', { name: '取消' }).click()
    assert.equal(notificationWrites.length, 0)
    await click('设为仅站内')
    await click('确认切换')
    await visible('已切换为仅站内提醒')
    assert.deepEqual(notificationWrites, [
      { _save_source: 'notifications', login_guard: { notify_channel: 'local' } },
    ])
    await page.locator('.nt-stats').getByText('仅站内', { exact: true }).waitFor()
    await page.setViewportSize({ width: 375, height: 812 })
    assert.ok(await page.locator('.nt-page').evaluate((el) => el.scrollWidth <= el.clientWidth + 1))
    expectCalls()
    assert.deepEqual(errors, [])
    console.log(
      'Offline admin checks passed: model list, isolated health, skill patches, upload and send controls',
    )
  } finally {
    await browser.close()
  }
}

main().catch((e) => {
  console.error(e)
  process.exitCode = 1
})
