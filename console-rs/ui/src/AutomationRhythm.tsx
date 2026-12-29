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
  session_seconds: ['会话保留时长', 3600, 5, 150, '秒'],
  pending_seconds: ['未答问题补充时长', 600, 0, 90, '秒'],
  merge_wait_ms: ['等下一条消息', 8000, 200, 1800, '毫秒'],
  merge_max_wait_ms: ['最长合并等待', 15000, 500, 5000, '毫秒'],
  merge_max_messages: ['单轮最多合并', 12, 2, 5, '条'],
  help_confidence_pct: ['求助置信度下限', 100, 50, 90, '%'],
  help_min_interval_seconds: ['求助最短间隔', 300, 0, 5, '秒'],
  busy_messages_per_minute: ['繁忙门槛', 120, 3, 8, '条/分钟'],
  busy_cooldown_pct: ['繁忙时主动间隔', 500, 100, 180, '%'],
  casual_max_chars: ['闲聊回复上限', 200, 8, 36, '字'],
  technical_max_chars: ['专业回答上限', 1000, 30, 180, '字'],
} as const

export const sessionSwitches = [
  'session_enabled',
  'cross_topic',
  'merge_enabled',
  'dynamic_cooldown',
  'natural_voice',
  'avoid_service_tone',
] as const
type Key = keyof typeof sessionFields
type Toggle = (typeof sessionSwitches)[number]
type Settings = Partial<
  Record<Key, number> &
    Record<Toggle, boolean> & { followup_seconds: number; time_decay: boolean; decay_reset_seconds: number }
>
const tabs = [
  {
    id: 'session',
    title: '会话衔接',
    icon: MessagesSquare,
    power: 'session_enabled',
    label: '记住同一人的对话',
    fields: ['session_seconds', 'pending_seconds'],
    extra: 'cross_topic',
  },
  {
    id: 'merge',
    title: '连发合并',
    icon: Layers3,
    power: 'merge_enabled',
    label: '等对方说完再回复',
    fields: ['merge_wait_ms', 'merge_max_wait_ms', 'merge_max_messages'],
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
    fields: ['casual_max_chars', 'technical_max_chars'],
    extra: 'avoid_service_tone',
  },
] as const

export const setting = (p: Settings, key: Key) => p[key] ?? sessionFields[key][3]
const seconds = (n: number) => (n >= 60 && n % 60 === 0 ? n / 60 + ' 分钟' : n + ' 秒')
export function checkSession(p: Settings) {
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
  const across = same > 0 ? Math.max(0, Math.min(setting(p, 'session_seconds'), reset)) : 0
  const pending = Math.max(0, Math.min(same, across, setting(p, 'pending_seconds')))
  return { same, across: p.cross_topic === false ? 0 : across, pending }
}
const spanLabel = (v: number) => (v ? seconds(v) : '关闭')

export function SessionEditor({ value, put }: { value: Settings; put: (change: Settings) => void }) {
  const [tab, setTab] = useState<(typeof tabs)[number]['id']>('session')
  const section = tabs.find((t) => t.id === tab)!
  const keys = [section.power, ...section.fields, ...('extra' in section ? [section.extra] : [])]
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
          <button type="button" onClick={() => put({ followup_seconds: 120 })}>
            启用 120 秒连续对话
          </button>
        </div>
      )}
      {enabled ? (
        <>
          {tab === 'session' && (
            <>
              <div className="as-story" aria-label="实际会话时限">
                <span>
                  同话题追问<b>{spanLabel(times.same)}</b>
                </span>
                <span>
                  同一人换题<b>{spanLabel(times.across)}</b>
                </span>
                <span>
                  未答补充<b>{spanLabel(times.pending)}</b>
                </span>
              </div>
              {toggle('cross_topic', '同一人继续问我时允许换话题')}
              <small>
                同话题按上方的连续对话时长跟进。换话题按会话保留时长判断，转问别人时不插话。未答补充取三个时长里的最小值，设
                0 关闭。开启时间衰减后，所有时限都受话题重置时间约束。
              </small>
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
              <small>
                同一成员先 @ 再补充问题时也会等一等，合并后按 @
                本人优先处理。等待越长，越容易收齐消息，回复也稍晚。
              </small>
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
              <small>
                闲聊时短一些，解释专业问题时留足篇幅。口语化、反问和熟悉度可在下方的说话风格与成员设置中调整。
              </small>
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
        {section.fields.map((k) => {
          const [label, max, min, def, unit] = sessionFields[k]
          const amount = num(k)
          const bad =
            !Number.isInteger(amount) ||
            amount < min ||
            amount > max ||
            (k === 'merge_max_wait_ms' && amount < num('merge_wait_ms'))
          return (
            <div className="as-control" key={k}>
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
        })}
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
                  ].join(' · ')}
          </dd>
        </div>
        <div>
          <dt>连发合并</dt>
          <dd>
            {p.merge_enabled === false
              ? '关闭'
              : '等待 ' +
                setting(p, 'merge_wait_ms') / 1000 +
                ' 秒，最长 ' +
                setting(p, 'merge_max_wait_ms') / 1000 +
                ' 秒，最多 ' +
                setting(p, 'merge_max_messages') +
                ' 条'}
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
              : '闲聊 ' +
                setting(p, 'casual_max_chars') +
                ' 字 · 专业 ' +
                setting(p, 'technical_max_chars') +
                ' 字' +
                (p.avoid_service_tone !== false ? ' · 少用客服套话' : '')}
          </dd>
        </div>
      </dl>
    </details>
  )
}
