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
      rules = [],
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
    // Closed allowlist, including redirects and popup requests. Never continue a route.
    await ctx.route('**/*', async (route) => {
      const req = route.request(),
        url = new URL(req.url()),
        key = req.method() + ' ' + url.pathname
      if (url.origin !== origin) return fail(route, 'Blocked non-test origin')
      const json = (value) => route.fulfill({ json: value })
      if (key === 'GET /v1/live') return json(snapshot())
      if (key === 'GET /v1/overview') return json(overview)
      if (key === 'GET /v1/policy') {
        if (![primary, other].includes(url.searchParams.get('chat')))
          return fail(route, 'Unexpected policy target')
        return json(policy)
      }
      if (key === 'POST /v1/rule') {
        const input = req.postDataJSON()
        rules.push(input)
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
    const decision = page.locator('.au-decision')
    const selfName = page.getByLabel('我在本群的昵称', { exact: true })
    await details.getByText(policy.personality).waitFor()
    assert.equal(await selfName.inputValue(), '')
    assert.match(await page.locator('#au-self-help').innerText(), /单独提到昵称不算点名.*留空也可启用/)
    assert.doesNotMatch(await page.locator('.au-self-name').innerText(), /已自动识别/)
    assert.equal(await trigger.count(), 0)
    assert.equal(await skip.count(), 0)
    assert.equal(await page.getByLabel('冷却时间（秒）').count(), 0)
    assert.equal(await page.locator('.au-instruction').count(), 0)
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
    assert.equal(await details.getByText('人格设置').getAttribute('href'), '/classic#persona')
    assert.equal(await details.getByText('接话策略').getAttribute('href'), '/classic#talk')
    assert.match(await decision.innerText(), /得分 22 \/ 门槛 38[\s\S]*评分未达门槛[\s\S]*\+30[\s\S]*-8/)
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    await save.click()
    await state.getByText(/仅生成草稿.*人格与评分/).waitFor()
    assert.deepEqual(rules[3], {
      rule: { ...rules[0].rule, trigger: '交接助手', strategy: 'persona' },
    })
    assert.equal(rules[3].rule.self_name, '')
    await page.reload()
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
    await details.getByText(policy.personality).waitFor()
    assert.equal(await selfName.inputValue(), '')
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
    await button('取消编辑').click()
    assert.equal(await selfName.inputValue(), nickname)
    await button('简单规则').click()
    assert.equal(await selfName.count(), 0)
    await button('使用当前群').click()
    await button('人格与评分').click()
    await details.getByText(policy.personality).waitFor()
    assert.equal(await selfName.inputValue(), '')
    await save.click()
    await state.getByText(new RegExp(other)).waitFor()
    assert.deepEqual(rules[7], { rule: { ...rules[3].rule, chat: other, self_name: '' } })
    assert.equal(sends.length, 2)
    assert.deepEqual(errors, [])
    console.log('PASS  群昵称选填、校验、保存和跨群隔离。所有请求均由本地模拟接口处理。')
  } finally {
    await browser.close()
  }
}

browserTest().catch((error) => {
  console.error(error)
  process.exitCode = 1
})
