import { useState } from 'react'
import {
  ArrowRight,
  Clock3,
  Layers3,
  MessageCircleMore,
  MessagesSquare,
  RotateCcw,
  SlidersHorizontal,
} from 'lucide-react'

// [label, inclusive upper bound, inclusive lower bound, default, unit]
export const sessionFields = {
  parallel_limit: ['同时跟进人数', 12, 1, 3, '人'],
  atmosphere_window_seconds: ['观察时长', 900, 30, 120, '秒'],
  busy_messages: ['活跃门槛', 100, 4, 12, '条'],
  participation_pct: ['我的发言占比上限', 100, 5, 25, '%'],
  session_seconds: ['会话保留时长', 3600, 5, 180, '秒'],
  pending_seconds: ['未答问题补充时长', 600, 0, 300, '秒'],
  task_seconds: ['任务跟进时长', 3600, 30, 600, '秒'],
  merge_wait_ms: ['等下一条消息', 8000, 200, 1800, '毫秒'],
  merge_max_wait_ms: ['最长合并等待', 15000, 500, 15000, '毫秒'],
  merge_max_messages: ['单轮最多合并', 12, 2, 8, '条'],
  merge_direct_ms: ['完整 @ 问句', 2000, 200, 800, '毫秒'],
  merge_mention_ms: ['仅 @ 等正文', 8000, 500, 4000, '毫秒'],
  merge_task_ms: ['任务补充', 10000, 1000, 5000, '毫秒'],
  help_confidence_pct: ['求助置信度下限', 100, 50, 90, '%'],
  help_min_interval_seconds: ['求助最短间隔', 300, 0, 5, '秒'],
  busy_messages_per_minute: ['繁忙门槛', 120, 3, 8, '条/分钟'],
  busy_cooldown_pct: ['繁忙时主动间隔', 500, 100, 180, '%'],
  greeting_timeout_ms: ['招呼等待上限', 8000, 0, 3500, '毫秒'],
  greeting_max_chars: ['招呼回复上限', 60, 4, 16, '字'],
  style_history_count: ['参考最近回复', 12, 1, 6, '条'],
  casual_max_chars: ['闲聊回复上限', 200, 8, 36, '字'],
  technical_max_chars: ['专业回答上限', 1000, 30, 180, '字'],
} as const

export const sessionSwitches = [
  'independent_source',
  'atmosphere_enabled',
  'session_enabled',
  'task_enabled',
  'implicit_semantic',
  'adaptive_merge',
  'learn_intervals',
  'style_memory',
  'avoid_repeat',
  'cross_topic',
  'merge_enabled',
  'dynamic_cooldown',
  'natural_voice',
  'avoid_service_tone',
] as const
type Key = keyof typeof sessionFields
type Toggle = (typeof sessionSwitches)[number]
export const quoteModes = { auto: '穿插时引用', always: '始终引用', off: '不引用' } as const
export type QuoteMode = keyof typeof quoteModes
type Settings = Partial<
  Record<Key, number> &
    Record<Toggle, boolean> & {
      quote_mode: QuoteMode
      followup_seconds: number
      semantic: boolean
      time_decay: boolean
      decay_reset_seconds: number
    }
>
const tabs = [
  {
    id: 'session',
    title: '会话衔接',
    icon: MessagesSquare,
    power: 'session_enabled',
    label: '记住同一人的对话',
    fields: ['session_seconds', 'pending_seconds', 'task_seconds'],
    extra: ['cross_topic', 'task_enabled', 'implicit_semantic'],
  },
  {
    id: 'merge',
    title: '连发合并',
    icon: Layers3,
    power: 'merge_enabled',
    label: '等对方说完再回复',
    fields: [
      'merge_wait_ms',
      'merge_direct_ms',
      'merge_mention_ms',
      'merge_task_ms',
      'merge_max_wait_ms',
      'merge_max_messages',
    ],
    extra: ['adaptive_merge', 'learn_intervals'],
  },
  {
    id: 'cooldown',
    title: '动态冷却',
    icon: Clock3,
    power: 'dynamic_cooldown',
    label: '按求助和群活跃度调整间隔',
    fields: [
      'help_confidence_pct',
      'help_min_interval_seconds',
      'busy_messages_per_minute',
      'busy_cooldown_pct',
    ],
  },
  {
    id: 'tone',
    title: '自然语气',
    icon: MessageCircleMore,
    power: 'natural_voice',
    label: '按聊天内容调整表达',
    fields: [
      'greeting_max_chars',
      'greeting_timeout_ms',
      'casual_max_chars',
      'technical_max_chars',
      'style_history_count',
    ],
    extra: ['avoid_service_tone', 'style_memory', 'avoid_repeat'],
  },
] as const

export const setting = (p: Settings, key: Key) => p[key] ?? sessionFields[key][3]
const seconds = (n: number) => (n >= 60 && n % 60 === 0 ? n / 60 + ' 分钟' : n + ' 秒')
export function checkSession(p: Settings) {
  if (p.quote_mode != null && !Object.hasOwn(quoteModes, p.quote_mode)) return '请重新选择微信引用方式。'
  for (const key of Object.keys(sessionFields) as Key[]) {
    const [label, max, min] = sessionFields[key]
    const n = p[key]
    if (n != null && (!Number.isInteger(n) || n < min || n > max))
      return label + '需在 ' + min + ' 至 ' + max + ' 之间，且为整数。'
  }
  if (setting(p, 'merge_max_wait_ms') < setting(p, 'merge_wait_ms'))
    return '最长合并等待不能小于等待下一条消息的时间。'
  return ''
}

function windows(p: Settings) {
  const reset = p.time_decay === false ? Infinity : (p.decay_reset_seconds ?? 1800)
  const same = Math.max(0, Math.min(p.followup_seconds ?? 0, reset))
  const bound = (key: Key) =>
    same > 0 && p.session_enabled !== false ? Math.max(0, Math.min(setting(p, key), reset)) : 0
  return {
    same,
    across: p.cross_topic === false ? 0 : bound('session_seconds'),
    pending: bound('pending_seconds'),
    task: p.task_enabled === false ? 0 : bound('task_seconds'),
  }
}
const spanLabel = (v: number) => (v ? seconds(v) : '关闭')

export function RhythmSlider({
  name: k,
  value,
  put,
}: {
  name: Key
  value: Settings
  put: (change: Settings) => void
}) {
  const [label, max, min, def, unit] = sessionFields[k]
  const amount = setting(value, k)
  const bad =
    !Number.isInteger(amount) ||
    amount < min ||
    amount > max ||
    (k === 'merge_max_wait_ms' && amount < setting(value, 'merge_wait_ms'))
  return (
    <div className="as-control">
      <label htmlFor={'as-' + k}>{label}</label>
      <div className="as-amount">
        <input
          type="number"
          id={'as-' + k}
          aria-label={label + '（' + unit + '）'}
          className="input"
          step={1}
          min={min}
          max={max}
          aria-invalid={bad}
          value={value[k] ?? ''}
          placeholder={String(def)}
          onChange={(e) => put({ [k]: e.target.value === '' ? undefined : e.target.valueAsNumber })}
        />
        <span>{unit}</span>
      </div>
      <input
        type="range"
        aria-label={label + '滑块'}
        min={min}
        max={max}
        aria-valuetext={amount + ' ' + unit}
        value={Math.min(max, Math.max(min, amount))}
        onChange={(e) => put({ [k]: e.target.valueAsNumber })}
      />
    </div>
  )
}

export function SessionEditor({ value, put }: { value: Settings; put: (change: Settings) => void }) {
  const [tab, setTab] = useState<(typeof tabs)[number]['id']>('session')
  const section = tabs.find((t) => t.id === tab)!
  const keys = [section.power, ...section.fields, ...('extra' in section ? section.extra : [])]
  const enabled = value[section.power] !== false
  const modified = keys.some((k) => value[k] != null)
  const num = (k: Key) => setting(value, k)
  const toggle = (key: Toggle, label: string) => (
    <label className="as-toggle">
      <span>{label}</span>
      <input
        role="switch"
        type="checkbox"
        aria-label={label}
        checked={value[key] !== false}
        onChange={(e) => put({ [key]: e.target.checked })}
      />
    </label>
  )
  const followup = (value.followup_seconds ?? 0) > 0
  const times = windows(value)
  return (
    <section className="as-editor" aria-labelledby="au-rhythm">
      <div className="au-head">
        <h3 id="au-rhythm" tabIndex={-1}>
          <SlidersHorizontal size={16} />
          对话节奏
        </h3>
        <button
          type="button"
          disabled={!modified}
          onClick={() => put(Object.fromEntries(keys.map((k) => [k, undefined])))}
        >
          <RotateCcw size={13} />
          本项恢复默认
        </button>
      </div>
      <div className="as-tabs" role="group" aria-label="选择节奏设置">
        {tabs.map(({ id, icon: Icon, title }) => (
          <button type="button" key={id} aria-pressed={tab === id} onClick={() => setTab(id)}>
            <Icon size={16} aria-hidden="true" />
            {title}
          </button>
        ))}
      </div>
      {toggle(section.power, section.label)}
      {tab === 'session' && !followup && (
        <div className="as-note">
          <span>连续对话已关闭。开启后才能按上轮问答跟进。</span>
          <button type="button" onClick={() => put({ followup_seconds: 180 })}>
            启用 180 秒连续对话
          </button>
        </div>
      )}
      {enabled ? (
        <>
          {tab === 'session' && (
            <>
              <div className="as-story as-windows" aria-label="实际会话时限">
                <span>
                  同话题追问<b>{spanLabel(times.same)}</b>
                </span>
                <span>
                  同一人换题<b>{spanLabel(times.across)}</b>
                </span>
                <span>
                  未答补充<b>{spanLabel(times.pending)}</b>
                </span>
                <span>
                  任务跟进<b>{spanLabel(times.task)}</b>
                </span>
              </div>
              <small>
                同话题用连续对话时长，换题用会话保留时长。未答补充与任务各自计时，补充时长设 0
                即关闭。开启衰减后，话题重置会结束跟进。
              </small>
              {toggle('cross_topic', '同一人继续问我时允许换话题')}
              {toggle('task_enabled', '跟进任务，累积目标和条件')}
              {toggle('implicit_semantic', '用语义判断没有点名的追问')}
              {value.implicit_semantic !== false && (
                <small>
                  {value.semantic !== true
                    ? '请先开启本群「语义判断」，再由模型核对含蓄的追问。'
                    : '结合上轮对话辨别「那再加一列呢」这类补充。明确 @ 本人优先，转问别人时不插话。'}
                </small>
              )}
            </>
          )}
          {tab === 'merge' && (
            <>
              <div className="as-story" aria-label="消息合并设置">
                <span>
                  连续发来<b>最多 {num('merge_max_messages')} 条</b>
                </span>
                <ArrowRight size={15} aria-hidden="true" />
                <span>
                  等 {num('merge_wait_ms') / 1000} 秒<b>最长 {num('merge_max_wait_ms') / 1000} 秒</b>
                </span>
                <ArrowRight size={15} aria-hidden="true" />
                <span>
                  一起判断<b>一次回复</b>
                </span>
              </div>
              {toggle('adaptive_merge', '按消息内容调整等待时长')}
              {value.adaptive_merge !== false ? (
                <>
                  <ul className="as-waits" aria-label="合并等待时间对比">
                    {(
                      [
                        ['merge_direct_ms', '完整 @ 问句'],
                        ['merge_wait_ms', '普通消息'],
                        ['merge_mention_ms', '仅 @ 等正文'],
                        ['merge_task_ms', '任务补充'],
                      ] as const
                    ).map(([key, label]) => {
                      const limit = Math.max(1, num('merge_max_wait_ms'))
                      const target = Math.max(0, Math.min(num(key), limit))
                      return (
                        <li key={key}>
                          <span>{label}</span>
                          <span aria-hidden="true">
                            <i style={{ width: (target / limit) * 100 + '%' }} />
                          </span>
                          <b>
                            {num(key) > limit ? '封顶 ' : ''}
                            {target / 1000} 秒
                          </b>
                        </li>
                      )
                    })}
                  </ul>
                  {toggle('learn_intervals', '参考成员连发间隔')}
                  <small>
                    图示为各场景的基础等待。实际等待随连发节奏调整，整轮不超过最长合并等待。先 @
                    再补正文也保留 @ 本人优先。
                  </small>
                </>
              ) : (
                <small>各场景统一使用「等下一条消息」。先 @ 再补正文也保留 @ 本人优先。</small>
              )}
            </>
          )}
          {tab === 'cooldown' && (
            <>
              <div className="as-story" aria-label="主动接话间隔变化">
                <span>
                  公开求助<b>{num('help_min_interval_seconds')} 秒</b>
                </span>
                <span>
                  平时<b>原间隔</b>
                </span>
                <span>
                  群聊繁忙<b>× {num('busy_cooldown_pct') / 100}</b>
                </span>
              </div>
              <small>
                只有高把握的公开求助才可能缩短主动间隔。群里繁忙时优先拉长间隔。每小时和连续次数仍受限，明确 @
                本人照常优先。
              </small>
            </>
          )}
          {tab === 'tone' && (
            <>
              {toggle('avoid_service_tone', '少用客服套话')}
              {toggle('style_memory', '参考本群最近回复的语气')}
              {toggle('avoid_repeat', '避免重复开头和表达')}
              {value.style_memory === false && value.avoid_repeat !== false && (
                <small>开启「参考本群最近回复的语气」后，才能根据近期回复避免重复。</small>
              )}
              <small>参考本群近 24 小时内已发出的回复。打招呼尽量简短，解释专业问题时留足篇幅。</small>
              <div className="as-greeting">
                <Clock3 size={15} aria-hidden="true" />
                <span>
                  {num('greeting_timeout_ms') > 0 ? (
                    <>
                      只有明确 @ 本人的简单招呼，模型超过 <b>{num('greeting_timeout_ms') / 1000} 秒</b>{' '}
                      没回复时，才用简短招呼应声。等待上限设 0 可关闭。
                    </>
                  ) : (
                    '招呼超时应答已关闭。将等待上限设为大于 0 的毫秒数即可启用。'
                  )}
                </span>
              </div>
            </>
          )}
        </>
      ) : (
        <small>
          {
            {
              session: '关闭后沿用相邻两轮、同一话题的追问方式。',
              merge: '每次按一条新消息判断，收到后不再等待补充。',
              cooldown: '主动接话沿用固定间隔。被动回复仍使用单独的限额。',
              tone: '使用原有群人格和说话风格，关闭这里的自然语气调整。',
            }[tab]
          }
        </small>
      )}
      <div className="as-controls">
        {section.fields.map((k) => (
          <RhythmSlider key={k} name={k} value={value} put={put} />
        ))}
      </div>
      <small>
        滑动或输入数字。留空用默认值，保存规则后只对本群生效。
        {!enabled && '本项关闭时保留数值，重新开启后生效。'}
      </small>
    </section>
  )
}

export function SavedRhythm({ policy: p }: { policy: Settings }) {
  const times = windows(p)
  return (
    <details className="as-saved">
      <summary>已保存的对话节奏</summary>
      <dl>
        <div>
          <dt>多人接话</dt>
          <dd>
            同时跟进 {setting(p, 'parallel_limit')} 人 · {quoteModes[p.quote_mode ?? 'auto']} ·{' '}
            {p.independent_source === false ? '仅微信桌面' : '启用辅助采集'}
          </dd>
        </div>
        <div>
          <dt>群聊氛围</dt>
          <dd>
            {p.atmosphere_enabled === false
              ? '关闭'
              : '观察 ' +
                seconds(setting(p, 'atmosphere_window_seconds')) +
                ' · ' +
                setting(p, 'busy_messages') +
                ' 条起活跃 · 我的发言占比达到 ' +
                setting(p, 'participation_pct') +
                '% 后暂停主动接话'}
          </dd>
        </div>
        <div>
          <dt>会话衔接</dt>
          <dd>
            {!p.followup_seconds
              ? '连续对话已关闭'
              : p.session_enabled === false
                ? '仅相邻追问'
                : [
                    '同话题 ' + spanLabel(times.same),
                    '换话题 ' + spanLabel(times.across),
                    '未答补充 ' + spanLabel(times.pending),
                    '任务跟进 ' + spanLabel(times.task),
                    '含蓄追问语义判断' + (p.implicit_semantic !== false && p.semantic ? '开启' : '关闭'),
                  ].join(' · ')}
          </dd>
        </div>
        <div>
          <dt>连发合并</dt>
          <dd>
            {p.merge_enabled === false
              ? '关闭'
              : (p.adaptive_merge === false ? '统一等待 ' : '普通消息等待 ') +
                setting(p, 'merge_wait_ms') / 1000 +
                ' 秒，最长 ' +
                setting(p, 'merge_max_wait_ms') / 1000 +
                ' 秒，最多 ' +
                setting(p, 'merge_max_messages') +
                ' 条' +
                (p.adaptive_merge === false
                  ? ''
                  : ' · 完整 @ ' +
                    setting(p, 'merge_direct_ms') / 1000 +
                    ' 秒 · 仅 @ ' +
                    setting(p, 'merge_mention_ms') / 1000 +
                    ' 秒 · 任务 ' +
                    setting(p, 'merge_task_ms') / 1000 +
                    ' 秒' +
                    (p.learn_intervals === false ? '' : ' · 参考连发间隔'))}
          </dd>
        </div>
        <div>
          <dt>主动冷却</dt>
          <dd>
            {p.dynamic_cooldown === false
              ? '固定间隔'
              : '求助 ≥ ' +
                setting(p, 'help_confidence_pct') +
                '% 时最短 ' +
                seconds(setting(p, 'help_min_interval_seconds')) +
                '，每分钟 ' +
                setting(p, 'busy_messages_per_minute') +
                ' 条起按 ' +
                setting(p, 'busy_cooldown_pct') +
                '%'}
          </dd>
        </div>
        <div>
          <dt>自然语气</dt>
          <dd>
            {p.natural_voice === false
              ? '关闭'
              : '招呼 ' +
                setting(p, 'greeting_max_chars') +
                ' 字 · 闲聊 ' +
                setting(p, 'casual_max_chars') +
                ' 字 · 专业 ' +
                setting(p, 'technical_max_chars') +
                ' 字' +
                (p.avoid_service_tone !== false ? ' · 少用客服套话' : '') +
                (p.style_memory !== false ? ' · 参考最近 ' + setting(p, 'style_history_count') + ' 条' : '') +
                (p.style_memory !== false && p.avoid_repeat !== false ? ' · 避免重复' : '') +
                (setting(p, 'greeting_timeout_ms') > 0
                  ? ' · 简单 @ 招呼等 ' + setting(p, 'greeting_timeout_ms') / 1000 + ' 秒后应声'
                  : ' · 招呼超时应答关闭')}
          </dd>
        </div>
      </dl>
    </details>
  )
}
