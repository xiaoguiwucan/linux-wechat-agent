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
    const sends = [],
      generations = [],
      errors = []
    let chat = primary,
      revision = 'r1',
      uncertain = false,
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
      messages: [unrelated, question].map((text) => ({
        sender: '小禾',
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
    const fail = (route, reason) => {
      errors.push(reason)
      return route.abort('blockedbyclient')
    }
    // Closed allowlist, including redirects and popup requests. Never continue a route.
    await ctx.route('**/*', async (route) => {
      const req = route.request(),
        url = new URL(req.url()),
        key = req.method() + ' ' + url.pathname
      if (url.origin !== origin) return fail(route, 'Blocked non-test origin')
      const json = (value) => route.fulfill({ json: value })
      if (key === 'GET /v1/live') return json(snapshot())
      if (key === 'GET /v1/overview') return json(overview)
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
    uncertain = true
    await send.click()
    await final.click()
    await button('已核对并清空草稿').waitFor()
    assert.ok(await send.isDisabled())
    assert.equal(await editor.inputValue(), archived)
    await editor.press('Control+Enter')
    assert.ok(!(await modal.isVisible()))
    assert.equal(sends.length, 2)
    assert.notEqual(sends[0].request_id, sends[1].request_id)
    assert.deepEqual(errors, [])
    console.log('PASS  手机布局、已有草稿保护、回显不明时禁止重发。所有请求均由本地模拟接口处理。')
  } finally {
    await browser.close()
  }
}

browserTest().catch((error) => {
  console.error(error)
  process.exitCode = 1
})
