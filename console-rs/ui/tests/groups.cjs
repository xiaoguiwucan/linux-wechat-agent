// Exercise only synthetic records and a mock refresh; never use a live WeChat endpoint.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { chromium } = require('playwright')
const root = process.env.GROUPS_BUILD || path.resolve(__dirname, '../build')
const origin = 'https://groups.invalid'
const active = {
  id: 'one',
  name: '晨跑搭子 · 五公里',
  active: true,
  configured: true,
  archived: false,
  ambiguous: false,
  can_refresh: true,
  mode: 'auto',
  complete: true,
  source: 'snapshot',
  captured_at: '2026-06-02T01:15:00Z',
  member_count: 8,
}
const other = {
  ...active,
  active: false,
  can_refresh: false,
  source: 'archive',
  complete: false,
  captured_at: null,
  archived: true,
  mode: 'draft',
  member_count: null,
}
const groups = [
  active,
  { ...other, id: 'two', name: '城市摄影社', member_count: 26 },
  { ...other, id: 'three', name: '读书会', source: 'observed', mode: 'off' },
  { ...other, id: 'empty', name: '徒步小队', source: 'none' },
  { ...other, id: 'dup1', name: '讨论组', ambiguous: true },
  { ...other, id: 'dup2', name: '讨论组', ambiguous: true },
  { ...other, id: 'many', name: '一起看展', configured: false },
  { ...other, id: 'long', name: 'abcd'.repeat(56), configured: false },
]
const names = ['林一', '阿榛', '小禾', '夏天', '小禾', '青山', '晨风', '陈皮']
const member = (name, source = 'snapshot', extra = {}) => ({
  name,
  source,
  nickname: '',
  remark: '',
  group_nickname: '',
  alias: '',
  ...extra,
})
const profiles = {
  one: names.map((n) => member(n)),
  two: [member('阿北', 'archive', { nickname: '小北', remark: '领队', alias: 'photoABC' })],
  three: [member('小林', 'observed')],
  empty: [],
  dup1: [],
  dup2: [],
  many: Array.from({ length: 280 }, (_, i) => member('参观者 ' + (i + 1), 'archive')),
  long: [member('x'.repeat(240), 'archive', { remark: 'Y'.repeat(200) })],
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
  try {
    const ctx = await browser.newContext({ serviceWorkers: 'block', offline: true })
    let fail = false,
      failDetail = false,
      delay = false,
      canRefresh = true,
      requests = 0
    const errors = []
    await ctx.route('**/*', async (route) => {
      const req = route.request(),
        url = new URL(req.url()),
        op = req.method() + ' ' + url.pathname
      const deny = () => {
        errors.push(op)
        return route.abort('blockedbyclient')
      }
      if (url.origin !== origin) return deny()
      if (
        req.method() === 'GET' &&
        /^\/(?:mark\.svg|assets\/[\w.-]+\.(?:js|css|svg|woff2?))?$/.test(url.pathname)
      ) {
        return route.fulfill({
          path: path.join(root, url.pathname === '/' ? 'index.html' : url.pathname.slice(1)),
        })
      }
      const send = (json) => route.fulfill({ json })
      if (op === 'GET /v1/live')
        return send({
          sessions: [],
          messages: [],
          active: active.name,
          members: 8,
          logged_in: true,
          group: true,
          verified: true,
        })
      if (op === 'GET /v1/overview')
        return send({
          models: { profiles: [] },
          archive: {},
          deliveries: { items: [] },
          monitor: {},
          rule: {},
        })
      if (op === 'GET /v1/groups') {
        const id = url.searchParams.get('id')
        if (!id) return send({ groups, warnings: [] })
        const group = groups.find((g) => g.id === id)
        if (!group) return deny()
        if (failDetail) return route.fulfill({ status: 503, json: { ok: false, error: '资料暂不可用' } })
        if (delay && id === 'two') await new Promise((r) => setTimeout(r, 240))
        return send({
          group: { ...group, can_refresh: group.can_refresh && canRefresh },
          members: profiles[id],
          warnings: [],
        })
      }
      if (op === 'POST /v1/refresh-members') {
        if (!canRefresh || JSON.stringify(req.postDataJSON()) !== JSON.stringify({ chat: active.name }))
          return deny()
        requests++
        if (fail)
          return route.fulfill({ status: 422, json: { ok: false, error: '群聊已变化，请核对后重试。' } })
        profiles.one[0] = member('小岚')
        return send({ ok: true, member_count: 8, loaded_count: 8, complete: true })
      }
      return deny()
    })
    if (ctx.routeWebSocket) await ctx.routeWebSocket('**/*', (ws) => ws.close())
    const page = await ctx.newPage()
    page.setDefaultTimeout(6000)
    page.on('pageerror', (e) => errors.push(e.message))
    const view = page.getByRole('region', { name: '群资料', exact: true })
    const directory = page.getByRole('region', { name: '群组目录' })
    const group = (name) => directory.getByRole('button').filter({ hasText: name }).first()
    const button = (name) => page.getByRole('button', { name, exact: true })
    const find = (txt) => view.getByText(txt, { exact: true })
    const search = view.getByRole('searchbox')
    const sync = button('同步本群成员')
    const roster = view.getByRole('listitem')
    const goto = async (chat) => {
      await page.goto(origin + '/#groups' + (chat ? '?chat=' + encodeURIComponent(chat) : ''))
      await page.locator('.wd-groups').waitFor()
    }
    const checkWidth = async () => {
      const [width, viewport] = await page.evaluate(() => [document.documentElement.scrollWidth, innerWidth])
      assert.ok(width <= viewport + 1, '页面出现横向滚动 ' + width + ' / ' + viewport)
    }
    await page.setViewportSize({ width: 1440, height: 900 })
    await page.goto(origin + '/#home')
    const nav = page.getByRole('navigation', { name: '主导航' })
    assert.equal(await nav.getByRole('link').count(), 7)
    const quick = button('快速上手')
    await quick.waitFor()
    if ((await quick.getAttribute('aria-expanded')) !== 'true') await quick.click()
    assert.equal(await page.locator('#guide a').count(), 5)
    assert.equal(await page.locator('#guide a').last().getAttribute('href'), '#automation?view=simulate')
    await page.keyboard.press('Control+k')
    await page.getByPlaceholder('输入会话名或功能名称').fill('群员')
    await page.getByRole('dialog').getByRole('link', { name: '群组与成员' }).click()
    await find(names[0]).waitFor()
    assert.equal(await find('小禾').count(), 2)
    assert.equal(await roster.count(), 8)
    const link = view.getByRole('link', { name: '接话设置' })
    assert.equal(
      await link.getAttribute('href'),
      '#automation?chat=' + encodeURIComponent(active.name) + '&view=settings',
    )
    const shot = async (name) => {
      if (!process.env.GROUPS_SHOTS) return
      fs.mkdirSync(process.env.GROUPS_SHOTS, { recursive: true })
      await page.screenshot({
        path: path.join(process.env.GROUPS_SHOTS, name + '.png'),
        fullPage: true,
        animations: 'disabled',
      })
    }
    await shot('directory')
    await search.fill('小禾')
    assert.equal(await roster.count(), 2)
    await button('清空搜索成员或备注').click()
    await sync.click()
    await page.keyboard.press('Escape')
    assert.equal(requests, 0)
    await sync.click()
    await button('取消').click()
    assert.equal(requests, 0)
    fail = true
    await sync.click()
    await button('确认同步').click()
    await view.getByRole('alert').waitFor()
    assert.equal(requests, 1)
    assert.equal(await find(names[0]).count(), 1)
    fail = false
    await sync.click()
    await button('确认同步').click()
    await find('小岚').waitFor()
    assert.equal(requests, 2)
    await group('城市摄影社').click()
    await find('阿北').waitFor()
    assert.ok((await view.innerText()).includes('仅有部分名单'))
    assert.equal(await sync.count(), 0)
    for (const term of ['小北', '领队', 'photoabc']) {
      await search.fill(term)
      assert.equal(await roster.count(), 1)
    }
    await group('读书会').click()
    await find('小林').waitFor()
    assert.equal(await search.inputValue(), '')
    assert.match(await view.innerText(), /仅含发过消息的昵称/)
    await group('讨论组').click()
    assert.equal(await link.count(), 0)
    assert.equal(await sync.count(), 0)
    await group('徒步小队').click()
    await find('尚未读取成员名单').waitFor()
    delay = true
    await group('城市摄影社').click()
    await group(active.name).click()
    await find('小岚').waitFor()
    await page.waitForTimeout(300)
    assert.equal(await find('阿北').count(), 0)
    assert.equal(await roster.count(), 8)
    delay = false
    failDetail = true
    await button('刷新目录').click()
    await view.getByRole('alert').waitFor()
    assert.equal(await sync.count(), 0)
    assert.equal(await roster.count(), 8)
    failDetail = false
    await button('重读资料').click()
    await sync.waitFor()
    canRefresh = false
    await button('刷新目录').click()
    await sync.waitFor({ state: 'hidden' })
    await view.getByText(/请先结束搜索/).waitFor()
    const filter = directory.getByRole('searchbox')
    await filter.fill('一起')
    await group('一起看展').click()
    await find('参观者 280').waitFor()
    assert.equal(await link.count(), 0)
    const frame = await page
      .locator('.gd-grid')
      .evaluate((n) => [
        n.scrollHeight,
        n.clientHeight,
        document.documentElement.scrollHeight,
        window.innerHeight,
      ])
    assert.ok(frame[0] > frame[1] && frame[2] <= frame[3] + 2, '群成员需要在面板内滚动 ' + frame.join('/'))
    await filter.fill('')
    await group('abcd').click()
    await roster.first().waitFor()
    for (const width of [1280, 1024, 820, 768, 700, 390, 320]) {
      await page.setViewportSize({ width, height: 760 })
      await checkWidth()
    }
    await button('切换群组').click()
    await group('读书会').click()
    await find('小林').waitFor()
    canRefresh = true
    await goto(active.name)
    await find('小岚').waitFor()
    await sync.waitFor()
    await checkWidth()
    await page.setViewportSize({ width: 390, height: 844 })
    await shot('directory-phone')
    await goto('讨论组')
    await directory.getByText(/无法唯一定位/).waitFor()
    assert.equal(await view.count(), 0)

    // Let the normal foreground timer discover a new room while the page
    // stays open. Subsequent visibility changes exercise the resume path.
    await page.setViewportSize({ width: 1440, height: 900 })
    await goto()
    await find('小岚').waitFor()
    const discovered = {
      ...active,
      name: '公园写生团',
      id: 'park',
      mode: 'off',
      configured: false,
      member_count: 53,
      source: 'none',
      complete: false,
      auto_status: 'waiting',
      captured_at: null,
    }
    active.active = false
    active.can_refresh = false
    groups.push(discovered)
    profiles.park = []
    await find('等待自动同步成员').waitFor({ timeout: 8500 })
    assert.equal(await view.locator('h2').innerText(), discovered.name)
    assert.doesNotMatch(await view.locator('h3').first().innerText(), /0/)
    assert.equal(await link.count(), 0)
    const resume = () => page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
    discovered.auto_status = 'reading'
    await resume()
    await find('正在自动同步成员').waitFor()
    assert.equal(await sync.count(), 0)
    await shot('auto-reading')
    const roster53 = Array.from({ length: 53 }, (_, i) => member('画友 ' + (i + 1)))
    profiles.park = roster53.slice(0, 15)
    Object.assign(discovered, {
      source: 'snapshot',
      auto_status: 'partial',
      captured_at: '2026-07-01T01:00:00Z',
    })
    await resume()
    await find('15 / 53').waitFor()
    assert.equal(await roster.count(), 15)
    await page.setViewportSize({ width: 320, height: 700 })
    await checkWidth()
    await shot('partial-phone')
    await search.fill('画友 5')
    assert.equal(await roster.count(), 1)
    await sync.click()
    profiles.park = roster53
    Object.assign(discovered, { complete: true, auto_status: 'ready', captured_at: '2026-07-01T01:00:09Z' })
    await resume()
    await button('取消').click()
    // The automatic read must arrive without clicking refresh or posting.
    await find('画友 53').waitFor({ timeout: 8500 })
    assert.equal(await search.inputValue(), '画友 5')
    await button('清空搜索成员或备注').click()
    assert.equal(await roster.count(), 53)
    await checkWidth()
    assert.equal(requests, 2)
    await page.setViewportSize({ width: 1440, height: 900 })
    await shot('auto-complete')
    profiles.park = []
    Object.assign(discovered, {
      auto_status: 'failed',
      auto_error: '读取超时',
      source: 'none',
      complete: false,
    })
    await resume()
    await view.getByText(/读取超时/).waitFor()
    assert.equal(await roster.count(), 53)
    await button('重试同步').click()
    await button('取消').click()
    assert.equal(requests, 2)
    await group('城市摄影社').click()
    await find('阿北').waitFor()
    await filter.fill('摄影')
    await search.fill('小北')
    active.active = true
    active.can_refresh = true
    discovered.active = false
    groups[1].member_count = 27
    await resume()
    await find('27 人').waitFor()
    assert.equal(await filter.inputValue(), '摄影')
    assert.equal(await view.locator('h2').innerText(), '城市摄影社')
    assert.equal(await search.inputValue(), '小北')
    assert.equal(await roster.count(), 1)
    assert.equal(requests, 2)
    assert.deepEqual(errors, [])
    console.log(
      'PASS  群组自动发现、等待读取、部分 15/53 → 完整 53、手选与搜索保留、同名群保护、弹窗隔离、失败保留旧名单与重试、手机布局。',
    )
  } finally {
    await browser.close()
  }
}
main().catch((e) => {
  console.error(e)
  process.exitCode = 1
})
