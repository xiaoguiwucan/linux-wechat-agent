// Run with node tests/admin.cjs against an existing production build.
// The browser is offline. Requests are fulfilled here or rejected, never forwarded.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { chromium } = require('playwright')

const root = path.resolve(__dirname, '../build')
const origin = 'https://admin.invalid'
const active = {
  id: 'main', name: '主配置', model: 'alpha', base_url: 'https://a.invalid/v1',
  active: true, configured: true, temperature: 0.5, context_window: 32000,
  max_tokens: 512, timeout_seconds: 15, health_check_enabled: false, health_check_interval_seconds: 120,
}
const backup = { ...active, id: 'backup', name: '备用配置', model: 'beta', base_url: 'https://b.invalid/v1', active: false }
const skills = [
  ['web-search', { tavily_api_key_configured: true, tavily_search_max_results: 5 }],
  ['official-account-reader', { fetch_title_enabled: true, cache_hours: 168 }],
  ['image-understanding', {
    base_url: 'https://a.invalid/v1', model: 'vision', api_key_configured: true,
    api_key_tail: 'fixture-only', auto_retry_failed_hours: 0, auto_analyze_chats: ['mock@chatroom'],
  }],
  ['meme-sender', { probability: 0.154, page: 1, num: 40, api_url: 'https://images.invalid' }],
].map(([id, data]) => ({
  name: id, skill_id: id, enabled: true, source: 'builtin', config: { enabled: true, ...data },
  permissions: id === 'meme-sender' ? ['send_image'] : ['send_text'],
}))

async function main() {
  assert.ok(fs.existsSync(path.join(root, 'index.html')), '需要已有的 UI build 目录')
  const executablePath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH
  const channel = !executablePath && !fs.existsSync(chromium.executablePath()) && process.platform === 'win32'
    ? 'msedge' : undefined
  const browser = await chromium.launch({
    headless: true, executablePath, channel,
    args: ['--disable-background-networking', '--host-resolver-rules=MAP * ~NOTFOUND'],
  })
  try {
    const ctx = await browser.newContext({ serviceWorkers: 'block', offline: true })
    const errors = [], calls = []
    let mode = 'normal', confirm = true
    const catalog = () => ({ active_id: 'main', profiles: mode === 'missing' ? [active] : [active, backup] })
    await ctx.route('**/*', async (route) => {
      const req = route.request(), url = new URL(req.url()), key = req.method() + ' ' + url.pathname
      const deny = () => {
        errors.push('Unexpected request ' + key)
        return route.abort('blockedbyclient')
      }
      if (url.origin !== origin || url.search) return deny()
      if (req.method() === 'GET' && /^\/(?:mark\.svg|assets\/[\w.-]+\.(?:js|css|svg|woff2?))?$/.test(url.pathname)) {
        return route.fulfill({ path: path.join(root, url.pathname === '/' ? 'index.html' : url.pathname.slice(1)) })
      }
      const json = (value) => route.fulfill({ json: value })
      if (key === 'GET /v1/live') return json({ sessions: [], messages: [], logged_in: false, active: '' })
      if (key === 'GET /v1/overview') return json({ models: catalog(), archive: {}, deliveries: { items: [] } })
      if (key === 'GET /v1/models') return json(catalog())
      if (key === 'GET /api/skills') return json({ skills, runs: [] })
      const body = req.method() === 'POST' ? req.postDataJSON() : null
      calls.push([key, body])
      if (key === 'GET /api/models') return json({ models: ['alpha', 'gamma', 'gamma', null], elapsed_ms: 10 })
      if (key === 'POST /api/check-llm') {
        if (mode === 'error') return json({ ok: false, error: 'fixture-only' })
        return json({
          ok: true, profile_id: mode === 'wrong' ? 'wrong' : body.profile_id,
          model: body.profile_id === 'backup' ? 'beta' : 'alpha', elapsed_ms: 55,
          message: 'fixture-only', checked_epoch: 1700000000,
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
    if (ctx.routeWebSocket) await ctx.routeWebSocket('**/*', (socket) => {
      errors.push('Unexpected websocket')
      return socket.close()
    })
    const page = await ctx.newPage()
    page.setDefaultTimeout(5500)
    page.on('pageerror', (e) => errors.push(e.message))
    page.on('dialog', (d) => confirm ? d.accept() : d.dismiss())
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
      ['normal', /连接正常 · 55 ms/], ['missing', /配置已变化/],
      ['wrong', /配置已变化/], ['error', /未能确认模型健康状态/],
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
    expectCalls(['POST /api/skills/test', {
      skill_id: 'image-understanding', text: '', send: false, confirm_action: false,
      image_upload: { filename: 'example.png', mime_type: 'image/png', data: 'data:image/png;base64,ZXhhbXBsZQ==' },
    }])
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
    expectCalls(['POST /api/skills/run', {
      ...meme, send: true, confirm_action: true, chat_username: 'mock@chatroom', chat_display_name: '模拟群',
    }])
    await idle()
    await choose('image-understanding')
    assert.equal(await upload.inputValue(), '')
    await choose('meme-sender')
    assert.equal(await field('目标会话标识').inputValue(), '')
    expectCalls()
    assert.deepEqual(errors, [])
    console.log('Offline admin checks passed: model list, isolated health, skill patches, upload and send controls')
  } finally {
    await browser.close()
  }
}

main().catch((e) => {
  console.error(e)
  process.exitCode = 1
})
