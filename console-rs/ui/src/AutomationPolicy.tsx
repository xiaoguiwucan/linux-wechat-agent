import { useEffect, useState } from 'react'
import {
  Clock3,
  MessagesSquare,
  RotateCcw,
  Sparkles,
  UsersRound,
  Trash2,
  Timer,
  ContactRound,
  Plus,
} from 'lucide-react'
import { api } from './api'
import {
  SessionEditor,
  checkSession,
  sessionSwitches,
  sessionFields,
  type QuoteMode,
} from './AutomationRhythm'
import { GroupConversation, type SourceState } from './GroupConversation'

export const activity = { quiet: '安静', normal: '正常', active: '活跃', wild: '发疯' }

const fields = {
  ...sessionFields,
  threshold: ['评分门槛', 100],
  semantic_low: ['语义判断下限', 100],
  semantic_high: ['语义判断上限', 100],
  semantic_confidence_pct: ['最低语义置信度（%）', 100],
  followup_seconds: ['连续对话时长（秒）', 3600],
  min_interval_seconds: ['最小回复间隔（秒）', 86400],
  hourly_limit: ['每小时回复上限', 1000],
  streak_limit: ['连续回复上限', 1000],
  passive_min_interval_seconds: ['被动回复间隔（秒）', 86400],
  passive_hourly_limit: ['被动每小时上限', 1000],
  passive_streak_limit: ['被动连续回复上限', 1000],
  send_delay_min_seconds: ['最短发送延时（秒）', 120],
  send_delay_max_seconds: ['最长发送延时（秒）', 120],
  typing_ms_per_char: ['每字输入时间（毫秒）', 1000],
  decay_strong_seconds: ['强关联截止（秒）', 86400],
  decay_recent_seconds: ['近期话题截止（秒）', 86400],
  decay_weak_seconds: ['弱关联截止（秒）', 86400],
  decay_reset_seconds: ['重置话题（秒）', 86400],
  ask_back_pct: ['主动反问概率', 100],
  emoji_pct: ['表情符号概率', 100],
  humor_pct: ['幽默程度', 100],
  casual_pct: ['口语化程度', 100],
  continue_pct: ['延续话题概率', 100],
  brief_pct: ['简短回复概率', 100],
  familiarity: ['默认熟悉程度', 100],
} as const
const defaults = {
  passive_min_interval_seconds: 0,
  passive_hourly_limit: 0,
  passive_streak_limit: 12,
  decay_strong_seconds: 30,
  decay_recent_seconds: 120,
  decay_weak_seconds: 600,
  decay_reset_seconds: 1800,
  ask_back_pct: 15,
  emoji_pct: 12,
  humor_pct: 30,
  casual_pct: 75,
  continue_pct: 20,
  brief_pct: 55,
  familiarity: 45,
  typing_ms_per_char: 90,
  semantic_low: 20,
  semantic_high: 64,
  semantic_confidence_pct: 75,
}
const decayKeys = [
  'decay_strong_seconds',
  'decay_recent_seconds',
  'decay_weak_seconds',
  'decay_reset_seconds',
] as const
const styleKeys = [
  'ask_back_pct',
  'emoji_pct',
  'humor_pct',
  'casual_pct',
  'continue_pct',
  'brief_pct',
  'familiarity',
] as const
const switches = [
  ...sessionSwitches,
  'semantic',
  'address_check',
  'topic_check',
  'time_decay',
  'dynamic_delay',
] as const
export const lengths = { short: '简短', balanced: '适中', detailed: '详细' }
type NumericKey = keyof typeof fields
type Toggle = (typeof switches)[number]
export type Overrides = Partial<Record<NumericKey, number>> &
  Partial<Record<Toggle, boolean>> & {
    instruction?: string
    mode?: keyof typeof activity
    persona_id?: string
    persona_text?: string
    reply_length?: keyof typeof lengths
    member_familiarity?: Record<string, number>
    quote_mode?: QuoteMode
  }

// These independent settings are owned by Diagnostics. Editing or resetting
// a reply rule must leave them intact, including explicit false and zero.
const runtimeKey = (key: string) =>
  /^(image|async|recall|recovery)_/.test(key) ||
  [
    'window_monitor', 'trace_enabled', 'quote_direct', 'quote_image', 'feed_dedup_seconds',
    'direct_retry_limit', 'direct_retry_seconds', 'room_isolation', 'room_recovery_seconds',
    'natural_chat', 'topic_interest', 'interest_bonus', 'quiet_bonus', 'quiet_minutes', 'answered_penalty',
    'topic_mode', 'topic_gap_minutes', 'topic_hourly_limit', 'topic_repeat_minutes',
    'topic_window_seconds', 'topic_confidence_pct', 'topic_pair_enabled', 'topic_text_enabled',
    'topic_image_enabled', 'topic_article_enabled', 'topic_folded_enabled',
    'topic_dynamic_enabled', 'topic_floor_pct', 'topic_ceiling_pct', 'topic_activity_pct',
    'topic_interest_weight', 'topic_learn_enabled', 'topic_profile_days', 'topic_learn_min', 'topic_preview_enabled',
    'continuity_guard', 'continuity_seconds', 'semantic_followup', 'casual_brevity',
    'vision_fast', 'vision_fast_tokens', 'vision_priority', 'vision_wait_seconds', 'vision_slow_seconds',
    'missed_alerts', 'reply_alert_seconds',
  ].includes(key)

// A missing value inherits the default. Preserve explicit false and zero and
// canonicalize the member map so a round trip through Rust does not look dirty.
export function overrides(input?: Overrides): Overrides {
  const keys = [
    'mode',
    'instruction',
    'persona_id',
    'persona_text',
    'reply_length',
    'quote_mode',
    ...switches,
    ...Object.keys(fields),
    ...Object.keys(input ?? {}).filter(runtimeKey).sort(),
  ] as (keyof Overrides)[]
  const result: Overrides = Object.fromEntries(
    keys.filter((key) => input?.[key] != null && (input[key] !== '' || runtimeKey(key))).map((key) => [key, input![key]]),
  )
  if (input?.member_familiarity && Object.keys(input.member_familiarity).length) {
    result.member_familiarity = Object.fromEntries(
      Object.entries(input.member_familiarity).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
    )
  }
  return result
}

export function overrideError(p: Overrides = {}) {
  const issue = checkSession(p)
  if (issue) return issue
  for (const key of Object.keys(fields) as NumericKey[]) {
    const value = p[key]
    if (value === undefined) continue
    const [label, max] = fields[key]
    const min = key.startsWith('decay_') ? 1 : 0
    if (
      !Number.isFinite(value) ||
      value < min ||
      value > max ||
      (!key.startsWith('send_delay_') && !Number.isInteger(value))
    )
      return (
        label +
        '需在 ' +
        min +
        ' 至 ' +
        max +
        (key.startsWith('send_delay_') ? ' 之间。' : ' 之间，且为整数。')
      )
  }
  if ((p.semantic_low ?? 20) > (p.semantic_high ?? 64))
    return '语义判断下限不能高于上限，默认区间为 20 至 64 分。'
  if (
    p.send_delay_min_seconds != null &&
    p.send_delay_max_seconds != null &&
    p.send_delay_min_seconds > p.send_delay_max_seconds
  )
    return '最短发送延时不能大于最长发送延时。'
  const cuts = decayKeys.map((k) => p[k] ?? defaults[k])
  if (cuts.some((v, i) => i > 0 && cuts[i - 1] >= v))
    return '时间衰减的四个时间点须从小到大排列，留空使用默认秒数。'
  if (Array.from(p.instruction || '').length > 1200) return '本群人格补充最多 1200 个字。'
  if (Array.from(p.persona_text || '').length > 2000) return '本群完整人格最多 2000 个字。'
  if (p.persona_text && !p.persona_text.trim()) return '本群完整人格不能只有空格。'
  const members = Object.entries(p.member_familiarity || {})
  if (members.length > 300) return '每群最多单独设置 300 位成员。'
  if (
    members.some(
      ([name, n]) =>
        !name ||
        name !== name.trim() ||
        /[\p{Cc}\p{Zl}\p{Zp}]/u.test(name) ||
        Array.from(name).length > 128 ||
        !Number.isInteger(n) ||
        n < 0 ||
        n > 100,
    )
  )
    return '请核对成员昵称和熟悉程度，数值应是 0 至 100 之间的整数。'
  return ''
}

export function GroupPolicy({
  chat,
  value = {},
  source,
  onChange,
}: {
  chat: string
  value?: Overrides
  source?: SourceState
  onChange: (policy: Overrides) => void
}) {
  const put = (change: Overrides) => onChange(overrides({ ...value, ...change }))
  const numeric = (key: NumericKey) => {
    const [label, max] = fields[key]
    const inherited = defaults[key as keyof typeof defaults]
    return (
      <label key={key}>
        {label}
        <input
          className="input"
          type="number"
          min={key.startsWith('decay_') ? 1 : 0}
          max={max}
          step={key.startsWith('send_delay_') ? 'any' : 1}
          placeholder={inherited == null ? '继承' : '默认 ' + inherited}
          value={value[key] ?? ''}
          onChange={(e) => put({ [key]: e.target.value === '' ? undefined : e.target.valueAsNumber })}
        />
      </label>
    )
  }
  const toggle = (key: Toggle, label: string) => (
    <select
      id={'au-' + key}
      aria-label={label}
      className="input"
      value={value[key] === undefined ? 'inherit' : String(value[key])}
      onChange={(e) => put({ [key]: e.target.value === 'inherit' ? undefined : e.target.value === 'true' })}
    >
      <option value="inherit">{key === 'semantic' ? '继承' : '默认开启'}</option>
      <option value="true">开启</option>
      <option value="false">关闭</option>
    </select>
  )
  const [bindingOpen, setBindingOpen] = useState(false)
  const followup = (value.followup_seconds ?? 0) > 0
  const cuts = decayKeys.map((k) => value[k] ?? defaults[k])
  const minutes = (n: number) => (n >= 60 && n % 60 === 0 ? n / 60 + ' 分钟' : n + ' 秒')
  return (
    <section className="au-custom" aria-label="本群独立策略">
      <div className="au-head">
        <h3>本群独立策略</h3>
        <button
          type="button"
          disabled={!Object.keys(value).some((key) => !runtimeKey(key))}
          onClick={() => onChange(Object.fromEntries(Object.entries(value).filter(([key]) => runtimeKey(key))))}
        >
          <RotateCcw size={13} />
          恢复继承
        </button>
      </div>
      <small>留空沿用默认或全局设置，保存后只对本群生效。</small>
      <GroupConversation value={value} put={put} source={source} />
      <details id="au-criteria" name="au-intent" className="au-advanced">
        <summary>
          <Sparkles size={16} />
          <span>评分与语义判断</span>
          <small>
            {value.mode ? activity[value.mode] : '默认活跃度'} ·{' '}
            {value.threshold != null ? value.threshold + ' 分' : '默认门槛'}
          </small>
        </summary>
        <div className="au-fields">
          <label>
            活跃度
            <select
              className="input"
              aria-label="活跃度"
              value={value.mode ?? ''}
              onChange={(e) => put({ mode: e.target.value as Overrides['mode'] })}
            >
              <option value="">继承</option>
              {Object.entries(activity).map(([id, label]) => (
                <option key={id} value={id}>
                  {label}
                </option>
              ))}
            </select>
          </label>
          {numeric('threshold')}
        </div>
        <div className="au-advanced">
          <div className="au-head">
            <label htmlFor="au-semantic">
              <Sparkles size={16} />
              语义判断
            </label>
            {toggle('semantic', '语义判断')}
          </div>
          <small>评分落在区间内时交给模型判断。含蓄追问可在「会话、合并与语气」里单独设置。</small>
          <div className="au-fields">
            {numeric('semantic_low')}
            {numeric('semantic_high')}
            {numeric('semantic_confidence_pct')}
          </div>
          <small>默认要求模型至少有 75% 的把握。调高后会更少主动插话，明确 @ 本人不受影响。</small>
        </div>
      </details>
      <details name="au-intent" className="au-advanced">
        <summary>
          <MessagesSquare size={16} />
          <span>会话、合并与语气</span>
          <small>连发合并 · 动态冷却 · 自然语气</small>
        </summary>
        <SessionEditor value={value} put={put} />
      </details>
      <details name="au-intent" className="au-advanced" id="au-followup">
        <summary>
          <Timer size={16} />
          <span>连续对话与时间衰减</span>
          <small>{value.followup_seconds ? value.followup_seconds + ' 秒' : '连续对话已关'}</small>
        </summary>
        <div className="au-advanced">
          <div className="au-fields">
            <div>
              <label className="au-check">
                <input
                  type="checkbox"
                  checked={followup}
                  onChange={(e) => put({ followup_seconds: e.target.checked ? 180 : 0 })}
                />
                <MessagesSquare size={16} />
                连续对话
              </label>
              <small>同一成员在时限内追问时使用被动回复限额。填 0 关闭。</small>
            </div>
            {numeric('followup_seconds')}
          </div>
          <div className="au-fields">
            <label>对话对象判断{toggle('address_check', '对话对象判断')}</label>
            <label>话题关联判断{toggle('topic_check', '话题关联判断')}</label>
          </div>
          <small>例如，群友转向老张提问时不插话，换了话题则重新判断。明确 @ 其他人仍会跳过。</small>
        </div>
        <div className="au-head au-setting">
          <label htmlFor="au-time_decay">根据消息间隔调整上下文</label>
          {toggle('time_decay', '时间衰减')}
        </div>
        <small>启用后，到达话题重置时间就不再接续上轮。下方时限也约束未答补充和任务跟进。</small>
        <div className="au-fields">{decayKeys.map(numeric)}</div>
        {value.time_decay !== false &&
          cuts.every((v, i) => v > 0 && v <= 86400 && (!i || v > cuts[i - 1])) && (
            <ol className="au-decay" aria-label="上下文影响时间线">
              {['强关联', '延续近期话题', '减弱旧话题', '仅明确关联时引用', '作为新话题'].map((label, i) => (
                <li key={label}>
                  <span>{i === 0 ? '刚刚' : minutes(cuts[i - 1]) + '后'}</span>
                  {label}
                </li>
              ))}
            </ol>
          )}
      </details>
      <details id="au-frequency" name="au-intent" className="au-advanced">
        <summary>
          <Clock3 size={16} />
          <span>回复频率与发送延时</span>
          <small>主动 / 被动 · 打字时间</small>
        </summary>
        <small>两种回复分别计数。间隔和次数填 0 表示不限。明确 @ 本人不受这两组限制。</small>
        <div className="au-action-line">
          <button
            type="button"
            onClick={() =>
              put({
                min_interval_seconds: 60,
                hourly_limit: 10,
                streak_limit: 2,
                passive_min_interval_seconds: 0,
                passive_hourly_limit: 0,
                passive_streak_limit: 12,
              })
            }
          >
            填入建议限额
          </button>
          <small>主动每小时 10 次，被动最多连回 12 次。保存后生效。</small>
        </div>
        <div className="au-subgroup">
          <h4>主动接话</h4>
          <small>群里有人求助或邀请大家讨论时使用。可降低频率，减少插话。</small>
          <div className="au-fields au-three">
            {numeric('min_interval_seconds')}
            {numeric('hourly_limit')}
            {numeric('streak_limit')}
          </div>
        </div>
        <div className="au-subgroup">
          <h4>被动回复</h4>
          <small>群友继续向助手追问时使用。默认不限制间隔和每小时次数，最多连续回复 12 次。</small>
          <div className="au-fields au-three">
            {numeric('passive_min_interval_seconds')}
            {numeric('passive_hourly_limit')}
            {numeric('passive_streak_limit')}
          </div>
        </div>
        <div className="au-subgroup">
          <div className="au-head">
            <label htmlFor="au-dynamic_delay">按字数调整发送延时</label>
            {toggle('dynamic_delay', '按字数调整发送延时')}
          </div>
          <small>开启后，按回复字数估算打字时间，在最短和最长延时内浮动。关闭后只在区间内随机等待。</small>
          <div className="au-fields au-three">
            {numeric('send_delay_min_seconds')}
            {numeric('send_delay_max_seconds')}
            {numeric('typing_ms_per_char')}
          </div>
        </div>
      </details>
      <details
        name="au-intent"
        className="au-advanced"
        onToggle={(e) => setBindingOpen(e.currentTarget.open)}
      >
        <summary>
          <ContactRound size={16} />
          <span>本群人格与说话风格</span>
          <small>
            {value.persona_text ? '本群人格' : value.persona_id ? '已绑定人格卡' : '人格补充 · 措辞偏好'}
          </small>
        </summary>
        <label className="au-instruction">
          <span>
            本群人格补充 <small>{Array.from(value.instruction || '').length} / 1200</small>
          </span>
          <textarea
            aria-label="本群人格补充"
            className="input"
            rows={3}
            placeholder="例如，回答交接问题时先说负责人，再说时间和进度。"
            value={value.instruction ?? ''}
            onChange={(e) => put({ instruction: e.target.value })}
          />
        </label>
        {bindingOpen && <PersonaBinding key={chat} chat={chat} value={value} put={put} />}
        <label className="au-instruction">
          <span>
            本群完整人格 <small>{Array.from(value.persona_text || '').length} / 2000</small>
          </span>
          <textarea
            aria-label="本群完整人格"
            className="input"
            rows={3}
            placeholder="例如，熟悉大家的老群友。交接时说重点，闲聊时偶尔开个玩笑。"
            value={value.persona_text ?? ''}
            onChange={(e) => put({ persona_text: e.target.value })}
          />
        </label>
        <small>填写后替代全局人格。本群人格补充仍然有效。留空则沿用全局人格。</small>
        <div className="au-head au-setting">
          <label htmlFor="au-length">回复长度偏好</label>
          <select
            className="input"
            id="au-length"
            value={value.reply_length ?? ''}
            onChange={(e) => put({ reply_length: e.target.value as Overrides['reply_length'] })}
          >
            <option value="">默认适中</option>
            {Object.entries(lengths).map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        </div>
        <small>概率影响每次生成时的偏好，具体用词由模型结合语境决定。数值留空恢复默认。</small>
        <div className="au-tuning">
          {styleKeys
            .filter((key) => key !== 'familiarity')
            .map((k) => (
              <Dial key={k} name={k} value={value} put={put} />
            ))}
        </div>
      </details>
      <details name="au-intent" className="au-advanced">
        <summary>
          <UsersRound size={16} />
          <span>成员熟悉程度</span>
          <small>{Object.keys(value.member_familiarity ?? {}).length + ' 人单独设置'}</small>
        </summary>
        <small>只影响说话语气，不会改变允许接话的群与排除名单。数值越高，语气越熟络。</small>
        <Dial name="familiarity" value={value} put={put} />
        <Familiarity key={chat} value={value} put={put} />
      </details>
    </section>
  )
}

type Part = { value: Overrides; put: (change: Overrides) => void }
function Dial({ name, value, put }: Part & { name: (typeof styleKeys)[number] }) {
  const label = fields[name][0]
  const current = value[name] ?? defaults[name]
  const update = (n?: number) => put({ [name]: n })
  return (
    <div className="au-dial">
      <div className="au-head">
        <label htmlFor={'au-num-' + name}>{label}</label>
        <span>
          <input
            id={'au-num-' + name}
            className="input"
            type="number"
            min={0}
            max={100}
            step={1}
            placeholder={String(defaults[name])}
            value={value[name] ?? ''}
            onChange={(e) => update(e.target.value === '' ? undefined : e.target.valueAsNumber)}
          />
          %
        </span>
      </div>
      <input
        aria-label={'滑动调整' + label}
        type="range"
        min={0}
        max={100}
        step={1}
        value={current}
        onChange={(e) => update(e.target.valueAsNumber)}
      />
    </div>
  )
}

function Familiarity({ value, put }: Part) {
  const [name, setName] = useState('')
  const [level, setLevel] = useState('')
  const nickname = name.trim()
  const map = value.member_familiarity || {}
  const entries = Object.entries(map)
  const invalid = Array.from(nickname).length > 128 || /[\p{Cc}\p{Zl}\p{Zp}]/u.test(nickname)
  const duplicate = Object.hasOwn(map, nickname)
  const n = level === '' ? (value.familiarity ?? defaults.familiarity) : Number(level)
  const addDisabled =
    !nickname || invalid || duplicate || !Number.isInteger(n) || n < 0 || n > 100 || entries.length >= 300
  const add = () => {
    if (addDisabled) return
    put({ member_familiarity: { ...map, [nickname]: n } })
    setName('')
    setLevel('')
  }
  return (
    <div className="au-members">
      <h4>
        单独设置成员 <small>{entries.length} / 300</small>
      </h4>
      <small>按完整群昵称匹配。同名成员可能使用相同设置，不要填写私密备注。</small>
      <div className="au-add">
        <label>
          成员昵称
          <input
            className="input"
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="完整群昵称"
            maxLength={256}
          />
        </label>
        <label>
          熟悉程度（%）
          <input
            className="input"
            type="number"
            min={0}
            max={100}
            step={1}
            value={level}
            onChange={(e) => setLevel(e.target.value)}
            placeholder={String(value.familiarity ?? defaults.familiarity)}
          />
        </label>
        <button className="btn" type="button" disabled={addDisabled} onClick={add}>
          <Plus size={14} />
          添加
        </button>
      </div>
      {(name || level) && (
        <small>
          {duplicate
            ? '该成员已添加，可在下方修改。'
            : invalid
              ? '昵称最多 128 个字，不能包含控制字符。'
              : addDisabled
                ? '请填写昵称和 0 到 100 之间的整数。'
                : '点击添加后，请记得保存群规则。'}
        </small>
      )}
      {entries.length > 0 && (
        <ul>
          {entries.map(([member, number]) => (
            <li key={member}>
              <span>{member}</span>
              <input
                className="input"
                type="number"
                aria-label={member + '的熟悉程度'}
                min={0}
                max={100}
                step={1}
                value={Number.isNaN(number) ? '' : number}
                onChange={(e) => put({ member_familiarity: { ...map, [member]: e.target.valueAsNumber } })}
              />
              <button
                type="button"
                aria-label={'移除成员 ' + member}
                onClick={() => {
                  const next = { ...map }
                  delete next[member]
                  put({ member_familiarity: next })
                }}
              >
                <Trash2 size={15} />
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

type ChatRow = { username: string; display_name: string; is_group?: boolean | number }
type Candidate = { person_key: string; display_name?: string; has_card?: boolean }
function PersonaBinding({ chat, value, put }: Part & { chat: string }) {
  const [choices, setChoices] = useState<Candidate[]>([])
  const [hint, setHint] = useState('')
  const [tick, setTick] = useState(0)
  useEffect(() => {
    if (!chat) return
    let live = true
    const sync = async () => {
      setChoices([])
      setHint('正在核对本群人格库…')
      try {
        const rows = await api<{ chats?: ChatRow[] }>('/api/chats')
        if (!live) return
        const matches = (rows.chats || []).filter((r) => r.display_name === chat || r.username === chat)
        const target = matches[0]?.username
        if (
          matches.length !== 1 ||
          !target?.endsWith('@chatroom') ||
          matches[0].is_group === false ||
          matches[0].is_group === 0
        ) {
          setHint('尚未同步到唯一匹配的群，可先填写本群完整人格。')
          return
        }
        const data = await api<{ chat_username: string; top10?: Candidate[] }>(
          '/api/style-personas?chat=' + encodeURIComponent(target),
        )
        if (!live) return
        if (data.chat_username !== target) throw Error()
        const cards = (data.top10 || []).filter((c) => c.person_key && c.has_card === true)
        setChoices(cards)
        setHint(cards.length ? '只列出本群已生成人格卡的成员。' : '暂无可用人格卡，可在「人格设置」中生成。')
      } catch {
        if (live) setHint('人格库暂时不可用。已保存的绑定不会自动更改。')
      }
    }
    void sync()
    return () => {
      live = false
    }
  }, [chat, tick])
  return (
    <div className="au-binding">
      <div className="au-head">
        <label htmlFor="au-persona">绑定本群人格卡</label>
        <button type="button" disabled={!chat} onClick={() => setTick((n) => n + 1)}>
          刷新人格库
        </button>
      </div>
      <select
        className="input"
        id="au-persona"
        value={value.persona_id ?? ''}
        onChange={(e) => put({ persona_id: e.target.value })}
      >
        <option value="">沿用人格设置</option>
        {value.persona_id && !choices.some((c) => c.person_key === value.persona_id) && (
          <option value={value.persona_id}>已保存的人格卡（待同步）</option>
        )}
        {choices.map((c) => (
          <option key={c.person_key} value={c.person_key}>
            {c.display_name || c.person_key}
          </option>
        ))}
      </select>
      <small>{chat ? hint : '选择群聊后可绑定人格卡。'}</small>
    </div>
  )
}
