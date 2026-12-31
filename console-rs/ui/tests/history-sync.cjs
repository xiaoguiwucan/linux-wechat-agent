// Called from navigation.cjs. Isolated sample data and a fail-closed mock
// ensure history browsing, verification and imports can never submit replies.
const assert = require('node:assert/strict')
const path = require('node:path')
const root = path.resolve(__dirname, '../build')
const origin = 'https://history-sync.invalid'
const first = '周末读书会 + 自习 & 甲'
const other = '天文摄影交流群'
const inactive = '临时活动群'
const post = '/v1/history-sync'
const settings = {
  enabled: true,
  mode: 'auto',
  interval_seconds: 60,
  lookback_days: 30,
  batch_size: 300,
  memory_enabled: true,
}
const now = 1767300120
function barrier() {
  let release
  const wait = new Promise((r) => {
    release = r
  })
  return { wait, release }
}

module.exports = async function historySync(browser) {
  const ctx = await browser.newContext({
    serviceWorkers: 'block',
    offline: true,
    viewport: { width: 1360, height: 830 },
  })
  const errors = [],
    writes = []
  const config = new Map([
    [first, settings],
    [other, { ...settings, mode: 'desktop' }],
    [inactive, { ...settings, enabled: false }],
  ])
  const cold = barrier(),
    pendingRun = barrier(),
    finishRun = barrier(),
    slow = barrier(),
    waiting = barrier()
  let wrong = false,
    hold = true,
    rejected = false,
    running = false
  const seenIds = new Set()
  let archiveState = 'waiting_for_account'
  let holdRun = false
  await ctx.route('**/*', async (route) => {
    const request = route.request()
    const { origin: site, pathname, searchParams } = new URL(request.url())
    const json = (data, status = 200) => route.fulfill({ status, json: data })
    function deny() {
      errors.push(request.method() + ' ' + pathname)
      return route.abort('blockedbyclient')
    }
    if (site !== origin) return deny()
    if (request.method() === 'POST') {
      if (pathname !== post) return deny()
      const body = request.postDataJSON()
      writes.push(body)
      if (body.action === 'run') {
        if (holdRun) {
          pendingRun.release()
          await finishRun.wait
        }
        running = true
      } else if (body.action === 'save') {
        if (rejected) return json({ ok: false, error: '本组同步条件已改变，请重试' }, 422)
        config.set(body.chat, body.settings)
      } else if (body.action === 'import') {
        let added = 0,
          duplicates = 0
        for (const m of body.messages) {
          if (seenIds.has(m.id)) duplicates++
          else {
            seenIds.add(m.id)
            added++
          }
        }
        return json({ ok: true, added, duplicates })
      } else return deny()
      return json({ ok: true })
    }
    if (request.method() !== 'GET') return deny()
    if (/^\/(?:mark\.svg|assets\/[\w.-]+\.(?:js|css|svg|woff2?))?$/.test(pathname))
      return route.fulfill({ path: path.join(root, pathname === '/' ? 'index.html' : pathname.slice(1)) })
    if (pathname === '/v1/live') return json({ logged_in: true, sessions: [], messages: [], active: '' })
    if (pathname === '/v1/records' || pathname === '/v1/archive') return json({ items: [] })
    if (pathname === '/v1/overview')
      return json({
        active_rules: 2,
        deliveries: { items: [] },
        archive: { sync_state: 'waiting_for_account' },
        history_sync: { enabled: 2, last_at: now, recovered: 12, review: 1 },
      })
    if (pathname !== post) return deny()
    const chat = searchParams.get('chat') || first
    if (!config.has(chat)) return deny()
    await cold.wait
    if (chat === other && hold) {
      waiting.release()
      await slow.wait
    }
    const status = searchParams.get('status')
    const offset = Number(searchParams.get('offset')),
      limit = Number(searchParams.get('limit'))
    const groups = Array.from(config, ([chat, group]) => ({
      chat,
      enabled: group.enabled,
      state: !group.enabled ? 'disabled' : chat === first && running ? 'running' : 'ready',
      recovered: chat === first ? 12 : 0,
      review: chat === first ? 1 : 0,
    }))
    const rows =
      chat === first
        ? Array.from({ length: 25 }, (_, i) => ({
            id: String(1000 - i),
            at: now - 41 * i,
            sender: ['小南', '星河', '鹿鸣'][i % 3],
            text: '校验用原文第 ' + (1 + i) + ' 条',
            kind: 'text',
            source: ['native', 'desktop', 'recovery', 'export', 'archive'][i % 5],
            status: i === 0 ? 'review' : i % 2 === 0 ? 'matched' : 'recovered',
            reason:
              i === 0
                ? '时间或发言人有待核对'
                : i % 2 === 0
                  ? '实时监听已收到本条消息'
                  : '在历史记录中找到早前的发言',
          }))
        : []
    const filtered = rows.filter((row) => status === 'all' || status === row.status)
    const items = filtered.slice(offset, offset + limit)
    if (wrong) items.push({ chat: other, id: 'mismatch', sender: '其他群的发言人', status: 'review' })
    return json({
      ok: true,
      chat,
      groups,
      settings: config.get(chat),
      items,
      total: filtered.length,
      offset,
      limit,
      source: {
        state: archiveState,
        archive_ready: false,
        archive_count: 0,
        detail: '微信历史库等待配置，桌面记录仍可使用。',
        updated_at: now,
      },
      progress: {
        state: groups.find((g) => g.chat === chat).state,
        last_at: now,
        live_at: now - 65,
        desktop_at: now - 12,
        detail: chat === first ? '已核对本群可用的桌面记录' : '本群记录已核验',
        next_at: now + 60,
        archive_at: 0,
        processed: 16,
        total: 48,
        scanned: rows.length,
        recovered: rows.length ? 12 : 0,
        matched: rows.length ? 12 : 0,
        review: rows.length ? 1 : 0,
        memory_count: 8,
      },
    })
  })
  try {
    const page = await ctx.newPage()
    page.on('pageerror', (e) => errors.push(String(e)))
    page.setDefaultTimeout(6500)
    const panel = page.getByRole('region', { name: '历史同步工作台' })
    const btn = (name) => panel.getByRole('button', { name, exact: typeof name === 'string' })
    const dialog = page.getByRole('dialog')
    const modal = (name) => dialog.getByRole('button', { name, exact: true })
    const sheet = page.getByLabel('核对明细')
    const shot = async (name) => {
      const dir = process.env.WECHAT_UI_PREVIEW_DIR
      if (dir) await page.screenshot({ path: path.join(dir, 'ui25-' + name + '.png'), animations: 'disabled' })
    }
    const fits = async (width) => {
      await page.setViewportSize({ width, height: width < 700 ? 850 : 780 })
      assert.equal(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
        true,
        'sync overflow ' + width,
      )
      if (await dialog.isVisible()) assert.ok(await dialog.evaluate((d) => d.scrollWidth <= d.clientWidth + 1))
    }
    await page.goto(origin + '/#home')
    await page.getByRole('button', { name: /历史同步.*待核对/ }).click()
    await btn('分群设置').waitFor()
    assert.ok(await btn('立即同步').isDisabled())
    cold.release()
    await panel.getByRole('heading', { name: first }).waitFor()
    await shot('desktop')
    assert.equal(await sheet.locator('summary').count(), 12)
    assert.match(await sheet.locator('time').first().innerText(), / 04:42$/)
    assert.match(await sheet.locator('time').nth(3).innerText(), / 04:39:57$/)
    assert.equal(await panel.getByRole('progressbar', { name: '历史库回看进度' }).getAttribute('value'), '16')
    await panel.getByText('历史库 · 近 30 天已核对 16 / 48').waitFor()
    assert.doesNotMatch(await panel.innerText(), /校验用原文/)
    await panel.getByText('来源详情').click()
    await panel.getByText(/微信历史库等待配置/).waitFor()
    await panel.getByText(/时间和相邻消息的顺序都与已有记录吻合时，可用于去重/).waitFor()
    await panel.getByText(/单条同文不能确认发言人/).waitFor()
    await panel.getByText('来源详情').click()
    await btn('下一页记录').click()
    await sheet.getByText('2 / 3').waitFor()
    await sheet.locator('summary').first().click()
    await sheet.getByText('校验用原文第 13 条').waitFor()
    await btn(/待核对.*1/).click()
    await sheet.getByText('共 1 条', { exact: true }).waitFor()
    assert.equal(await sheet.locator('summary').count(), 1)
    await sheet.getByText('聊天记录窗', { exact: true }).waitFor()
    await btn(/已补收.*12/).click()
    await sheet.getByText('已补收明细').waitFor()
    assert.equal(await sheet.locator('summary').count(), 12)
    await btn(/已去重.*12/).click()
    await sheet.getByText('已去重明细').waitFor()
    await btn(/全部记录.*25/).click()
    await sheet.getByText('共 25 条').waitFor()
    await btn(/天文摄影交流群/).click()
    await waiting.wait
    assert.doesNotMatch(await panel.innerText(), /校验用原文|已核对本群可用的桌面记录/)
    assert.ok(await btn('立即同步').isDisabled())
    await btn(/周末读书会/).click()
    await sheet.getByText('共 25 条').waitFor()
    hold = false
    slow.release()
    wrong = true
    await btn('刷新同步进度').click()
    await panel.getByRole('alert').waitFor()
    assert.ok(await btn('立即同步').isDisabled())
    assert.doesNotMatch(await panel.innerText(), /其他群的发言人/)
    wrong = false
    await btn('重试').click()
    await panel.getByRole('alert').waitFor({ state: 'detached' })
    assert.deepEqual(writes, [])
    for (const [state, label] of [
      ['waiting_for_access', '等待读取授权'],
      ['ambiguous_account', '账号待选择'],
      ['snapshot_changed', '等待稳定副本'],
      ['missing_source', '来源不可用'],
      ['identity_pending', '群身份待核对'],
      ['waiting_for_account', '等待数据源'],
    ]) {
      archiveState = state
      await btn('刷新同步进度').click()
      await panel.getByText('历史库 · ' + label).waitFor()
    }
    for (const width of [1120, 960, 750, 390, 320]) {
      await fits(width)
      if (width < 720) {
        const picker = panel.getByLabel('同步群组', { exact: true })
        assert.equal(await picker.inputValue(), first)
        assert.equal(await panel.getByRole('heading', { name: first }).count(), 0)
        const stats = panel.getByRole('group', { name: '漏收与去重统计' })
        assert.ok(await stats.evaluate((s) => s.offsetHeight < 75), 'mobile counters should fit on one row')
        const line = await sheet.locator('summary').first().boundingBox()
        assert.ok(line && line.y < (width === 390 ? 560 : 645), 'history should fit the first screen ' + width)
      }
      if (width === 320) await shot('narrow')
      if (width === 390) await shot('mobile')
    }
    await panel.getByLabel('同步群组', { exact: true }).selectOption(inactive)
    await panel.getByText(/在分群设置中开启/).waitFor()
    assert.ok(await btn('立即同步').isDisabled())
    assert.ok(await btn('导入记录').isDisabled())
    await btn('分群设置').click()
    await fits(320)
    await dialog.getByText(/清理缓存不影响微信原消息、历史库和手动导入的记录/).waitFor()
    await dialog.getByLabel('启用本群历史同步').check()
    await dialog.getByLabel('同步来源').selectOption('archive')
    await dialog.getByLabel('写入长期记忆索引').uncheck()
    await dialog.getByLabel('同步间隔').fill('14')
    assert.ok(await modal('保存设置').isDisabled())
    await dialog.getByLabel('同步间隔').fill('240')
    await dialog.getByLabel('回看范围').fill('180')
    await dialog.getByLabel('每批上限').fill('1200')
    await fits(1260)
    await shot('settings')
    rejected = true
    await modal('保存设置').click()
    await dialog.getByText(/本组同步条件已改变/).waitFor()
    assert.equal(await dialog.getByLabel('同步间隔').inputValue(), '240')
    rejected = false
    await modal('保存设置').click()
    await dialog.waitFor({ state: 'detached' })
    await panel.getByText('记忆写入已关').waitFor()
    assert.equal(writes.length, 2)
    assert.deepEqual(writes[1], {
      action: 'save',
      chat: inactive,
      settings: {
        enabled: true,
        mode: 'archive',
        interval_seconds: 240,
        lookback_days: 180,
        batch_size: 1200,
        memory_enabled: false,
      },
    })
    await btn(/天文摄影交流群/).click()
    await panel.getByText('仅微信桌面').waitFor()
    assert.ok(await btn('导入记录').isDisabled())
    await page.goto(origin + '/#history-sync?chat=' + encodeURIComponent(first))
    await sheet.getByText('共 25 条').waitFor()
    await btn('立即同步').click()
    await btn('同步中').waitFor()
    assert.ok(await btn('同步中').isDisabled())
    assert.deepEqual(writes.at(-1), { action: 'run', chat: first })
    running = false
    await btn('刷新同步进度').click()
    await btn('立即同步').waitFor()
    await btn('导入记录').click()
    await dialog.getByText(/所有文件均在浏览器本地转换/).waitFor()
    const upload = (value, name = 'sample.json', mimeType = 'application/json') =>
      dialog.getByLabel('选择聊天记录').setInputFiles({
        name,
        mimeType,
        buffer: Buffer.isBuffer(value)
          ? value
          : typeof value === 'string'
            ? Buffer.from(value, 'utf-8')
            : Buffer.from(JSON.stringify(value)),
      })
    const row = { id: 'stable', sender: '小南', at: now - 1600, text: '离线导入原文' }
    const file = { chat: first, messages: [row] }
    const largeBatch = {
      chat: first,
      messages: Array.from({ length: 520 }, (_, i) => ({
        ...row,
        id: 'bulk-' + i,
        at: now - 2000 + i,
        text: '批量记录 ' + i,
      })),
    }
    const chatLab = {
      chatlab: { version: '0.0.2', exportedAt: now + 30 },
      meta: { name: first, type: 'group', platform: 'wechat', ownerId: 'owner', groupAvatar: 'omit-this' },
      members: [{ platformId: 'friend', accountName: '昵称', avatar: 'omit-this' }],
      messages: [
        { type: 0, sender: 'owner', accountName: '本人', timestamp: now, content: '不导入本人记录' },
        { type: 80, sender: 'system', timestamp: now, content: '已加入本群' },
        {
          type: 0,
          sender: 'friend',
          groupNickname: '小南',
          accountName: '昵称',
          timestamp: now - 5,
          content: '原问题文本',
          platformMessageId: 'orig-1',
        },
        {
          type: 25,
          sender: 'friend',
          groupNickname: '小南',
          accountName: '昵称',
          timestamp: now,
          content: row.text,
          platformMessageId: 'native-8',
          replyToMessageId: 'orig-1',
        },
        ...Array.from({ length: 2 }, () => ({
          type: 0,
          sender: 'friend',
          timestamp: now,
          content: '同秒两条',
        })),
        { type: 1, sender: 'friend', timestamp: now, content: null },
        { type: 7, sender: 'friend', timestamp: now, title: '学习笔记', description: '周五复盘要点' },
      ],
    }
    for (const [bad, pattern, ext] of [
      [file, /请选择 .json/, 'sample.db'],
      [Buffer.from([0xff, 0x91]), /UTF-8 编码/, 'sample.json'],
      [Buffer.alloc(20 * 1024 * 1024 + 1), /文件超过 20 MiB/, 'sample.json'],
      [{ ...file, chat: other }, /群名与当前群不一致/],
      [{ ...file, password: 'unsupported' }, /文件只能包含/],
      [{ ...file, messages: [row, { ...row, sender: '小北' }] }, /冲突/],
      [{ ...file, messages: [{ ...row, at: now * 1000 }] }, /时间无效/],
      [{ ...chatLab, meta: { ...chatLab.meta, type: 'private' } }, /私聊/],
      [{ ...chatLab, meta: { ...chatLab.meta, platform: 'other' } }, /私聊/],
      [{ ...chatLab, meta: { ...chatLab.meta, name: other } }, /群名与当前群不一致/],
    ]) {
      await upload(bad, ext)
      await dialog.getByRole('alert').filter({ hasText: pattern }).waitFor()
      assert.ok(await modal('确认导入').isDisabled())
    }
    await upload({ ...file, messages: [row, row] })
    await dialog.getByText(/文件内重复 1 条/).waitFor()
    await upload(chatLab)
    await dialog.getByText(/已排除本人 1 条/).waitFor()
    assert.ok((await dialog.innerText()).includes(first + '」导入 6 条记录'))
    await fits(320)
    await fits(1360)
    await shot('import')
    assert.equal(writes.length, 3)
    await modal('确认导入').click()
    await dialog.waitFor({ state: 'detached' })
    const sent = writes.at(-1)
    assert.equal(sent.action, 'import')
    assert.equal(sent.chat, first)
    assert.equal(sent.messages.length, 6)
    assert.equal(sent.messages[1].id, 'native-8')
    assert.equal(sent.messages[1].text, '（引用 小南: 原问题文本） ' + row.text)
    assert.equal(sent.messages[2].sender, '昵称')
    assert.notEqual(sent.messages[2].id, sent.messages[3].id)
    assert.equal(sent.messages[4].text, '[图片]')
    assert.equal(sent.messages[5].kind, 'text')
    assert.equal(sent.messages[5].text, '[链接] 学习笔记 - 周五复盘要点')
    assert.doesNotMatch(JSON.stringify(sent), /omit-this|本人记录|platformMessageId|ownerId/)
    await btn('导入记录').click()
    await upload(chatLab)
    await dialog.getByText(/已排除本人 1 条/).waitFor()
    await modal('确认导入').click()
    await dialog.waitFor({ state: 'detached' })
    assert.deepEqual(writes.at(-1), sent)
    await btn('导入记录').click()
    await upload(file)
    await dialog.getByText(/将向.*导入 1 条记录/).waitFor()
    await modal('确认导入').click()
    await dialog.waitFor({ state: 'detached' })
    assert.deepEqual(writes.at(-1), { action: 'import', chat: first, messages: [{ ...row, kind: 'text' }] })
    assert.equal(writes.length, 6)

    // Auto-chunked >500-row upload splits into sequential <=500-row POSTs.
    await btn('导入记录').click()
    await upload(largeBatch, 'bulk.json')
    await dialog.getByText(/预计 2 批/).waitFor()
    await modal('确认导入').click()
    await dialog.waitFor({ state: 'detached' })
    assert.equal(writes.length, 8)
    assert.equal(writes[6].messages.length, 500)
    assert.equal(writes[7].messages.length, 20)

    // CSV import with Chinese headers & group filtering.
    await btn('导入记录').click()
    await upload(
      '时间,发言人,内容,群名\n2026-01-01 09:30:00,星河,"周六活动,准时见",' + first + '\n2026-01-01 09:31:00,他群人,过滤掉,其他群\n',
      'export.csv',
      'text/csv',
    )
    await dialog.getByText(/格式：CSV 单群记录/).waitFor()
    await dialog.getByText(/过滤其他群 1 条/).waitFor()
    await modal('确认导入').click()
    await dialog.waitFor({ state: 'detached' })
    assert.equal(writes.at(-1).messages.length, 1)
    assert.equal(writes.at(-1).messages[0].text, '周六活动,准时见')

    // JSONL import.
    await btn('导入记录').click()
    await upload(
      JSON.stringify({ at: now - 300, sender: '鹿鸣', text: 'JSONL测试消息' }) + '\n' +
        JSON.stringify({ chat: other, at: now - 299, sender: '旁人', text: '忽略' }) + '\n',
      'export.jsonl',
      'text/plain',
    )
    await dialog.getByText(/格式：JSONL 单群记录/).waitFor()
    await modal('确认导入').click()
    await dialog.waitFor({ state: 'detached' })
    assert.equal(writes.at(-1).messages.length, 1)
    assert.equal(writes.at(-1).messages[0].text, 'JSONL测试消息')

    // WeChat TXT export import.
    await btn('导入记录').click()
    await upload(
      '2026-01-01 10:00:00 小南\n早上好\n今天十点开会\n\n2026-01-01 10:01:00 小北\n小北 撤回了一条消息\n\n[2026-01-01 10:02:00] 鹿鸣: 收到\n',
      'wechat.txt',
      'text/plain',
    )
    await dialog.getByText(/格式：微信 TXT 导出/).waitFor()
    await dialog.getByText(/跳过 1 条系统或无效记录/).waitFor()
    await modal('确认导入').click()
    await dialog.waitFor({ state: 'detached' })
    assert.equal(writes.at(-1).messages.length, 2)
    assert.equal(writes.at(-1).messages[0].text, '早上好\n今天十点开会')
    assert.equal(writes.at(-1).messages[1].text, '收到')
    holdRun = true
    await btn('立即同步').click()
    await pendingRun.wait
    await page.goto(origin + '/#history-sync?chat=' + encodeURIComponent(other))
    await panel.getByRole('heading', { name: other }).waitFor()
    finishRun.release()
    await panel.getByText('仅微信桌面', { exact: true }).waitFor()
    assert.equal(await panel.getByRole('heading', { name: first }).count(), 0)
    assert.deepEqual(writes.at(-1), { action: 'run', chat: first })
    await page.getByRole('link', { name: '消息归档', exact: true }).click()
    await page.getByRole('button', { name: '历史消息', exact: true }).click()
    await page.getByText('来源 · 微信历史库').waitFor()
    await page.getByRole('link', { name: '查看分群补收' }).click()
    await sheet.getByText('共 25 条').waitFor()
    assert.ok(
      await page.evaluate(
        () => !/校验用原文|离线导入|同秒两条/.test(JSON.stringify([localStorage, sessionStorage])),
      ),
    )
    assert.deepEqual(errors, [])
    console.log('PASS  历史同步按群设置、进度与漏收筛选、乱序保护、本地文件核验、ChatLab 确认导入与重复 ID')
  } finally {
    cold.release()
    pendingRun.release()
    finishRun.release()
    slow.release()
    waiting.release()
    await ctx.close()
  }
}
