// node --test tests/test_console.cjs (Node 24). No browser, model or network.
// Full React workflows run separately via npm test in console-rs/ui.
const test = require('node:test')
const assert = require('node:assert/strict')
const { readFileSync } = require('node:fs')
const { join } = require('node:path')
const { stripTypeScriptTypes } = require('node:module')
const { runInNewContext } = require('node:vm')

// Evaluate the real pure helpers without importing React, styles or mounting the app.
function helpers(file, start, end, names, mocks = {}) {
  const source = readFileSync(join(__dirname, '../console-rs/ui/src', file), 'utf8')
  const first = source.indexOf(start),
    last = source.indexOf(end, first)
  assert.ok(first >= 0 && last > first, 'Missing helper section in ' + file)
  const ts = source.slice(first, last).replace(/^export /gm, '')
  const js = stripTypeScriptTypes(ts)
  return runInNewContext(js + '\n;({' + names + '})', mocks)
}

const settings = helpers(
  'Settings.tsx',
  'const isOn =',
  'function Badge(',
  'int,isOn,minutes,guardFields,verifiedPolicy',
)
const simple = helpers(
  'Automation.tsx',
  'const validTrigger =',
  'function usePolicy(',
  'validTrigger,selfNameError,checkGroup',
)
const rhythm = helpers(
  'AutomationRhythm.tsx',
  'export const sessionFields =',
  'const tabs =',
  'sessionFields,sessionSwitches',
)
const validation = helpers(
  'AutomationRhythm.tsx',
  'export const setting =',
  'const spanLabel =',
  'checkSession,windows',
  rhythm,
)
const group = helpers(
  'AutomationPolicy.tsx',
  'const fields =',
  'export function GroupPolicy(',
  'overrides,overrideError',
  { ...rhythm, ...validation },
)
const delivery = helpers('ReplyLab.tsx', 'const memberName =', 'const warning =', 'unique,uniqueMember')

test('either saved desktop mechanism prevents assuming the old guard can run', () => {
  assert.equal(settings.isOn({ auto_login: true, nightly_restart: false }), true)
  assert.equal(settings.isOn({ auto_login: false, nightly_restart: true }), true)
  assert.equal(settings.isOn({ auto_login: false, nightly_restart: false }), false)
  assert.throws(() => settings.verifiedPolicy({ settings: { auto_login: true }, running: false }))
  assert.throws(() => settings.guardFields({ config: {} }))
})

test('guard form never includes credentials or unrelated model data', () => {
  const guard = settings.guardFields({
    config: {
      login_guard: {
        enabled: false,
        notify_token: 'fixture',
        notify_webhook_url: 'fixture',
        check_interval_seconds: 30,
      },
      llm_profiles: [{}],
    },
  })
  assert.equal(guard.check_interval_seconds, 30)
  assert.equal(guard.enabled, false)
  assert.ok(!('notify_token' in guard || 'notify_webhook_url' in guard || 'llm_profiles' in guard))
})

test('midnight, invalid clocks and fractional schedule delays', () => {
  const gap = (settings.minutes('00:03') - settings.minutes('23:58') + 1440) % 1440
  assert.equal(gap, 5)
  assert.ok(settings.int(gap, 2, 720))
  for (const text of ['24:00', '00:60', '9:30', '']) assert.ok(Number.isNaN(settings.minutes(text)))
  for (const n of [1.5, 0, 61]) assert.equal(settings.int(n, 1, 60), false)
})

test('ordinary empty triggers and group nicknames cannot implicitly mention everyone', () => {
  for (const trigger of ['', ' 人', '人', '人名 ', '字'.repeat(33)])
    assert.equal(simple.validTrigger(trigger), false)
  assert.ok(simple.validTrigger('小助手'))
  for (const s of ['所有人', '全体成员', '全体', '@甲', '甲＠乙', '甲\n乙', ' 甲', '甲 ', '甲'.repeat(65)])
    assert.ok(simple.selfNameError(s))
  for (const s of ['', '甲', '🌿'.repeat(64)]) assert.equal(simple.selfNameError(s), '')
})

test('a duplicate, unverified or interrupted WeChat group is ineligible', () => {
  const live = {
    logged_in: true,
    verified: true,
    focused: true,
    group: true,
    editable: true,
    active: '甲',
    sessions: [{ name: '甲', selected: true }],
  }
  assert.equal(simple.checkGroup(live), '')
  for (const change of [
    { verified: false },
    { popup: true },
    { draft: true },
    { searching: true },
    { sessions: [...live.sessions, ...live.sessions] },
  ]) {
    assert.ok(simple.checkGroup({ ...live, ...change }))
  }
})

test('group overrides retain false and zero, validate intervals and discard unknown keys', () => {
  const options = group.overrides({
    semantic: false,
    followup_seconds: 0,
    threshold: 0,
    mode: '',
    instruction: '',
    extra: true,
  })
  assert.deepEqual({ ...options }, { semantic: false, followup_seconds: 0, threshold: 0 })
  assert.equal(group.overrideError(options), '')
  for (const p of [
    { semantic_low: 65 },
    { semantic_high: 19 },
    { threshold: 101 },
    { send_delay_min_seconds: 2, send_delay_max_seconds: 1.9 },
    { hourly_limit: -1 },
    { streak_limit: 3.5 },
    { followup_seconds: 3601 },
    { instruction: '语'.repeat(1201) },
  ]) {
    assert.ok(group.overrideError(p))
  }
  assert.equal(
    group.overrideError({
      semantic_low: 0,
      semantic_high: 100,
      send_delay_min_seconds: 0.2,
      followup_seconds: 3600,
    }),
    '',
  )
})

test('session overrides keep switches, enforce wait bounds and respect conversation expiry', () => {
  const input = { merge_enabled: false, natural_voice: false, pending_seconds: 0, help_min_interval_seconds: 0 }
  assert.deepEqual({ ...group.overrides(input) }, input)
  assert.equal(group.overrideError(input), '')
  for (const [key, [, max, min, value]] of Object.entries(rhythm.sessionFields)) {
    assert.ok(group.overrideError({ [key]: min - 1 }), key)
    assert.ok(group.overrideError({ [key]: max + 1 }), key)
    assert.equal(group.overrideError({ [key]: value }), '', key)
  }
  assert.ok(group.overrideError({ merge_wait_ms: 2300, merge_max_wait_ms: 2200 }))
  assert.deepEqual({ ...validation.windows({ followup_seconds: 120, decay_reset_seconds: 60 }) }, {
    same: 60, across: 60, pending: 60,
  })
  assert.deepEqual({ ...validation.windows({ followup_seconds: 0 }) }, { same: 0, across: 0, pending: 0 })
})

test('manual delivery rejects ambiguous chats, changed contacts and ambiguous blue mentions', () => {
  const chat = { username: 'a@chatroom', display_name: '演练群', is_group: true }
  assert.ok(delivery.unique([chat], chat))
  assert.equal(delivery.unique([chat, { ...chat, username: 'b@chatroom' }], chat), false)
  assert.equal(delivery.unique([{ ...chat, display_name: '已改名' }], chat), false)
  const user = { member_username: 'a', group_nickname: '甲', alias: 'test' }
  assert.ok(delivery.uniqueMember([user], user))
  assert.equal(delivery.uniqueMember([{ ...user, alias: 'changed' }], user), false)
  assert.equal(delivery.uniqueMember([user, { ...user, member_username: 'b' }], user), false)
  const all = { ...user, group_nickname: '所有人' }
  assert.equal(delivery.uniqueMember([all], all), false)
})

test('restoring an archived draft rechecks the live chat, preserves unfinished work and never posts', async () => {
  const requests = []
  let live = { verified: true, group: true, active: '乙' }
  let stored = '{}'
  const location = {}
  const ui = helpers('api.ts', 'export function savedDrafts', 'export function timeLabel', 'restoreDraft', {
    location,
    api: async (...args) => {
      requests.push(args)
      return live
    },
    sessionStorage: {
      getItem: () => stored,
      setItem: (_key, data) => {
        stored = data
      },
    },
  })
  await assert.rejects(ui.restoreDraft('甲', '原文'), /原群/)
  live.active = '甲'
  await ui.restoreDraft('甲', '原文')
  assert.equal(location.hash, 'inbox')
  await assert.rejects(ui.restoreDraft('甲', '不能覆盖'), /未完成/)
  assert.deepEqual(JSON.parse(stored), { 甲: { body: '原文' } })
  assert.deepEqual(requests, [['/v1/live'], ['/v1/live'], ['/v1/live']])
})
