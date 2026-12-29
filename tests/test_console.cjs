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
const analysis = helpers('AutomationLive.tsx', 'export function percentage', 'export function TurnAnalysis', 'percentage')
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
    same: 60, across: 60, pending: 60, task: 60,
  })
  assert.deepEqual({ ...validation.windows({ followup_seconds: 0 }) }, { same: 0, across: 0, pending: 0, task: 0 })
})

test('task and pending windows are independent, never wider than context reset', () => {
  const windows = settings => ({ ...validation.windows({ followup_seconds: 120, ...settings }) })
  assert.deepEqual(windows({}), { same: 120, across: 180, pending: 300, task: 600 })
  assert.deepEqual(windows({ cross_topic: false, task_enabled: false }), {
    same: 120, across: 0, pending: 300, task: 0,
  })
  assert.deepEqual(windows({ session_enabled: false }), { same: 120, across: 0, pending: 0, task: 0 })
  assert.deepEqual(windows({ pending_seconds: 0, decay_reset_seconds: 210 }), {
    same: 120, across: 180, pending: 0, task: 210,
  })
  assert.deepEqual(windows({ time_decay: false, decay_reset_seconds: 100, session_seconds: 150 }), {
    same: 120, across: 150, pending: 300, task: 600,
  })
})

test('new group controls preserve explicit off and respect the server ranges', () => {
  const expected = {
    merge_direct_ms: 800, merge_mention_ms: 4000, merge_task_ms: 5000, merge_max_wait_ms: 15000,
    merge_max_messages: 8, session_seconds: 180, pending_seconds: 300, task_seconds: 600,
    greeting_max_chars: 16, greeting_timeout_ms: 3500, style_history_count: 6,
  }
  for (const [key, value] of Object.entries(expected)) assert.equal(rhythm.sessionFields[key][3], value)
  const edited = { ...expected, adaptive_merge: false, learn_intervals: false, task_enabled: false,
    implicit_semantic: false, style_memory: false, avoid_repeat: false, followup_seconds: 120 }
  assert.deepEqual({ ...group.overrides(edited) }, edited)
  assert.equal(group.overrideError({ ...edited, merge_max_wait_ms: 2300 }), '')
  assert.ok(group.overrideError({ style_history_count: 1.5 }))
  assert.equal(group.overrides({ greeting_timeout_ms: 0 }).greeting_timeout_ms, 0)
  assert.deepEqual({ ...group.overrides({}) }, {})
})

test('semantic confidence excludes unavailable and non-semantic zero defaults', () => {
  const pct = (confidence, source = 'semantic', reason = '') => analysis.percentage({ confidence, source, reason })
  assert.equal(pct(0.932), 93)
  assert.equal(pct(75), 75)
  assert.equal(pct(1), 100)
  assert.equal(pct(0), 0)
  assert.equal(pct(0, 'rule'), undefined)
  assert.equal(pct(0, 'semantic', '语义判断不可用，本次保持安静'), undefined)
  for (const n of [-1, undefined, null, NaN, 101]) assert.equal(pct(n), undefined)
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
