import { MessagesSquare, Radio, RotateCcw, UsersRound } from 'lucide-react'
import { timeLabel } from './api'
import type { Decision } from './Automation'
import type { Overrides } from './AutomationPolicy'
import { quoteModes, RhythmSlider, setting, type QuoteMode } from './AutomationRhythm'
import './group-conversation.css'

const sourceLabels = {
  desktop: '微信桌面',
  notifications: '系统通知',
  atspi: '独立会话采集',
  archive: '消息归档',
}
const moods = { off: '氛围判断已关', quiet: '安静', normal: '日常', pair: '两人交谈', busy: '活跃' }

// Fixed, fictional history keeps the speaker order and timings reproducible.
// No chat history, model requests or sends are needed to populate an example.
const line = (age_seconds: number, sender: string, text: string) => ({
  age_seconds,
  sender,
  text,
  is_self_message: sender === '',
})
export const groupExamples = {
  多人穿插: {
    sender: '小夏',
    text: '路上四十分钟，还得提前十五分钟到',
    recent: [
      line(24, '小夏', '帮我算一下明早九点半到公司，几点出门？'),
      line(22, '', '路上要多久？'),
      line(13, '小宁', '我八点到车站，路上要二十分钟，几点出门？'),
      line(10, '', '七点四十出门。'),
    ],
  },
  两人交谈: {
    sender: '小宁',
    text: '那就老地方碰头吧',
    recent: [
      line(22, '小夏', '今晚还去打球吗？'),
      line(16, '小宁', '去啊，几点？'),
      line(9, '小夏', '七点半吧'),
    ],
  },
  发言偏多: {
    sender: '小夏',
    text: '还有谁知道周末会场几点开门？',
    recent: [
      line(23, '小宁', '明天还开会吗？'),
      line(20, '', '改周末了。'),
      line(12, '小林', '还是原来的会议室吗？'),
      line(10, '', '对，三楼那间。'),
    ],
  },
}

export function ExampleHistory({ example }: { example: (typeof groupExamples)[keyof typeof groupExamples] }) {
  return (
    <details className="ad-options" open>
      <summary>模拟群聊 · 前 {example.recent.length} 条</summary>
      <ol className="gc-lines">
        {example.recent.map(({ age_seconds, sender, text }) => (
          <li key={age_seconds}>
            <span>{age_seconds} 秒前</span>
            <strong>{sender || '我'}</strong>
            <span>{text}</span>
          </li>
        ))}
      </ol>
      <small>仅用以上示例和当前输入模拟。微信引用和投递需要在真实会话中核对。</small>
    </details>
  )
}

export type SourceState = {
  enabled: boolean
  connected: boolean
  notifications: boolean
  atspi: boolean
  archive: boolean
  events: number
  matched: number
  last_at: number | null
}

export type GroupDecision = {
  seq?: number
  parallel_count?: number
  parallel_limit?: number
  atmosphere?: keyof typeof moods
  atmosphere_messages?: number
  atmosphere_speakers?: number
  participation_pct?: number
  atmosphere_reason?: string
  quote_target?: string
  require_quote?: boolean
  isolated_sender?: boolean
  room_limited?: boolean
  message_source?: keyof typeof sourceLabels
}

const keys = [
  'parallel_limit',
  'quote_mode',
  'independent_source',
  'atmosphere_enabled',
  'atmosphere_window_seconds',
  'busy_messages',
  'participation_pct',
] as const
const quoteHelp = {
  auto: '多人并行、有人插话或收到引用时，自动引用对方的微信原消息。',
  always: '每次都用微信原生引用回复对方。',
  off: '仅在能安全紧跟对方原消息时回复。有人插话时可能无法发送。',
}

function SourceStatus({ source }: { source?: SourceState }) {
  const active = (['notifications', 'atspi', 'archive'] as const)
    .filter((k) => source?.[k])
    .map((k) => sourceLabels[k])
  return (
    <div className="gc-source" role="group" aria-label="本群消息来源状态">
      <Radio size={16} aria-hidden="true" />
      {!source ? (
        <span>暂无本群采集状态</span>
      ) : !source.enabled ? (
        <span>辅助采集当前未启用</span>
      ) : !source.connected ? (
        <span>辅助采集未连接，仍可通过微信桌面检查新消息。</span>
      ) : (
        <div>
          <strong>已连接{active.length ? ' · ' + active.join('、') : ''}</strong>
          <span>
            去重后 {source.events} 个事件 · 匹配正文 {source.matched} 条
            {source.last_at && Number.isFinite(new Date(source.last_at * 1000).getTime())
              ? ' · 最新 ' + timeLabel(new Date(source.last_at * 1000).toISOString())
              : ''}
          </span>
        </div>
      )}
    </div>
  )
}

export function GroupConversation({
  value,
  put,
  source,
}: {
  value: Overrides
  put: (change: Overrides) => void
  source?: SourceState
}) {
  const method = value.quote_mode ?? 'auto'
  const enabled = value.atmosphere_enabled !== false
  const remember = (value.followup_seconds ?? 0) > 0
  const toggle = (name: 'atmosphere_enabled' | 'independent_source', label: string) => (
    <label className="as-toggle">
      <span>{label}</span>
      <input
        type="checkbox"
        role="switch"
        aria-label={label}
        checked={value[name] !== false}
        onChange={(e) => put({ [name]: e.target.checked })}
      />
    </label>
  )
  return (
    <details id="au-people" name="au-intent" className="au-advanced">
      <summary>
        <MessagesSquare size={16} />
        <span>多人接话与引用</span>
        <small>
          {setting(value, 'parallel_limit')} 人 · {quoteModes[method]} ·{' '}
          {enabled ? '判断群聊氛围' : '氛围已关'}
        </small>
      </summary>
      <div className="gc-editor">
        <div className="au-head">
          <strong>按成员分别跟进</strong>
          <button
            type="button"
            disabled={!keys.some((key) => value[key] != null)}
            onClick={() => put(Object.fromEntries(keys.map((key) => [key, undefined])))}
          >
            <RotateCcw size={13} />
            恢复多人接话默认值
          </button>
        </div>
        <div className="as-controls">
          <RhythmSlider name="parallel_limit" value={value} put={put} />
          <label>
            微信引用方式
            <select
              className="input"
              aria-label="微信引用方式"
              value={method}
              onChange={(e) => put({ quote_mode: e.target.value as QuoteMode })}
            >
              {Object.entries(quoteModes).map(([key, label]) => (
                <option value={key} key={key}>
                  {label}
                </option>
              ))}
            </select>
          </label>
        </div>
        <small>
          {remember && '每人单独跟进。满员时只主动回应已有对话，明确 @ 本人仍必回。'}
          {quoteHelp[method]}
          {method !== 'off' && '引用核对失败时停止发送，不改发普通消息。'}
        </small>
        {!remember && (
          <div className="as-note">
            <span>连续对话已关。开启后才能分别跟进每位群友，@ 本人仍必回。</span>
            <button type="button" onClick={() => put({ followup_seconds: 180 })}>
              开启连续对话 180 秒
            </button>
          </div>
        )}
        {toggle('atmosphere_enabled', '判断群聊氛围和参与度')}
        {enabled ? (
          <>
            <div className="as-controls gc-mood">
              <RhythmSlider name="atmosphere_window_seconds" value={value} put={put} />
              <RhythmSlider name="busy_messages" value={value} put={put} />
              <RhythmSlider name="participation_pct" value={value} put={put} />
            </div>
            <small>
              群聊活跃或两人交谈时少插话，公开求助仍会判断。观察期内至少有 4
              条记录，且工作台已发消息占比达到上限，就暂停主动接话。追问和 @ 本人不受影响。
            </small>
          </>
        ) : (
          <small>不按氛围和发言占比限制主动接话，仍遵守本群回复频率。</small>
        )}
        {toggle('independent_source', '启用独立消息源辅助采集')}
        <small>
          {value.independent_source === false
            ? '关闭后仅通过微信桌面检查新消息。'
            : '辅助来源提供新消息线索。发送前仍要在微信核对群名、发言人和原消息。'}
        </small>
        <SourceStatus source={source} />
      </div>
    </details>
  )
}

const quoteLabel = (d: Decision) => (d.delivery === 'confirmed' ? '已引用' : '引用目标')

export function groupTags(d: Decision) {
  return [
    d.sender && '发言人 ' + d.sender,
    d.message_source && sourceLabels[d.message_source],
    d.quote_target && quoteLabel(d) + ' ' + d.quote_target,
    d.isolated_sender && '同名成员 · 单独处理',
    d.atmosphere && moods[d.atmosphere],
  ]
}

export function GroupTurn({ decision: d }: { decision: Decision }) {
  const mood = d.atmosphere && moods[d.atmosphere]
  const source = d.message_source && sourceLabels[d.message_source]
  const measured = mood && d.atmosphere !== 'off'
  const parallel = d.parallel_count != null && !!d.parallel_limit
  const quoting = !!d.quote_target || d.require_quote
  const unsent = d.delivery === 'failed' || d.delivery === 'cancelled'
  if (!(mood || source || parallel || quoting || d.isolated_sender)) return null
  return (
    <section className="gc-turn" aria-label="本轮群聊情况">
      <div>
        <UsersRound size={15} aria-hidden="true" />
        {d.sender && <strong>{d.sender}</strong>}
        {source && <span>来源 · {source}</span>}
        {d.quote_target && (
          <span>
            {quoteLabel(d)} · {d.quote_target}
          </span>
        )}
        {!d.quote_target && d.require_quote && <span>需引用原消息</span>}
        {parallel && (
          <span>
            此前跟进 {d.parallel_count} / {d.parallel_limit} 人
          </span>
        )}
      </div>
      {mood && (
        <div>
          <strong>{mood}</strong>
          {measured && d.atmosphere_speakers != null && <span>{d.atmosphere_speakers} 位群友发言</span>}
          {measured && d.atmosphere_messages != null && <span>{d.atmosphere_messages} 条消息</span>}
          {measured && d.participation_pct != null && (
            <span className="al-confidence">
              <meter aria-label="本轮我的发言占比" min={0} max={100} value={d.participation_pct} />
              我占 {d.participation_pct}%
            </span>
          )}
        </div>
      )}
      {d.isolated_sender && <span>群内存在同名成员，本轮不沿用旧对话。</span>}
      {d.atmosphere_reason && d.atmosphere_reason !== d.reason && <span>{d.atmosphere_reason}</span>}
      {quoting && unsent && (
        <span className="gc-warning">引用回复未完成。为避免回错人，系统不会改发普通消息。</span>
      )}
    </section>
  )
}
