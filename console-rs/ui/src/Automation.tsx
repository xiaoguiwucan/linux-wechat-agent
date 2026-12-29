import { useEffect, useRef, useState } from 'react'
import {
  Activity,
  ArrowUpRight,
  Bot,
  Check,
  CircleAlert,
  Clock3,
  Copy,
  FilePenLine,
  FileText,
  LoaderCircle,
  OctagonPause,
  Play,
  Power,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  Trash2,
  UsersRound,
  Zap,
} from 'lucide-react'
import { api, timeLabel } from './api'
import type { Live, Notify } from './api'
import { activity, lengths, GroupPolicy, overrideError, overrides, type Overrides } from './AutomationPolicy'
import './automation.css'

type Rule = {
  strategy: 'persona' | 'simple'
  mode: 'off' | 'draft' | 'auto'
  chat: string
  self_name?: string
  policy?: Overrides
  trigger: string
  instruction: string
  cooldown: number
}
type Policy = Omit<Overrides, 'mode'> & {
  mode: string
  mode_label: string
  threshold: number
  agent_name: string
  personality: string
  aliases: string[]
  auto_reply_enabled: boolean
  agent_enabled: boolean
  sender_enabled: boolean
  paused: boolean
  style_enabled: boolean
  send_delay_min_seconds: number
  send_delay_max_seconds: number
  poll_interval_seconds: number
  min_interval_seconds: number
  hourly_limit: number
  streak_limit: number
  allowed: boolean
  configured: boolean
  enabled?: boolean
  use_global?: boolean
  semantic?: boolean
  semantic_low?: number
  semantic_high?: number
  followup_seconds?: number
  instruction?: string
}
type Decision = Pick<Policy, 'threshold' | 'mode_label'> & {
  chat: string
  time: string
  score: number | null
  reason: string
  decision: string
  hits: { name: string; score: number }[]
  source?: string
  confidence?: number
  followup?: boolean
  lane?: 'active' | 'passive' | 'direct'
  topic?: string
  addressee?: string
  context_age?: number | null
  preview_reply?: string
  send_delay_seconds?: number
  context_stage?: string
}
type Monitor = { status?: string; checked?: string; last_decision?: Decision }
type RuleList = { rules: Rule[]; monitors: Record<string, Monitor> }
type Draft = { id: number; kind: string; chat: string; text: string; time: string }
type Props = { live: Live | null; overview: any; onChange: () => void; notify: Notify }

const modes = [
  { id: 'off', label: '关闭', icon: Power, hint: '不监听消息。保存后保留配置，方便下次开启。' },
  {
    id: 'draft',
    label: '仅生成草稿',
    icon: FilePenLine,
    hint: '模型生成的回复只保存在工作台，不会写入微信或发送。',
  },
  {
    id: 'auto',
    label: '自动发送',
    icon: Zap,
    hint: '匹配的消息会触发模型回复并直接发到目标群，开启前需再次核对群名。',
  },
] as const
// Rules saved before the strategy selector always used the simple trigger.
const initial: Rule = {
  strategy: 'simple',
  mode: 'off',
  chat: '',
  self_name: '',
  policy: {},
  trigger: '小助手',
  instruction: '',
  cooldown: 120,
}
const validTrigger = (text: string) => {
  const length = Array.from(text).length
  return length >= 2 && length <= 32 && text.trim() === text
}
function selfNameError(name = '') {
  if (Array.from(name).length > 64) return '群昵称最多 64 个字。'
  if (/[@＠\p{Cc}\p{Zl}\p{Zp}]/u.test(name) || name.trim() !== name)
    return '群昵称不能包含 @、换行或首尾空格。'
  if (name === '所有人' || name === '全体成员' || name === '全体')
    return '请输入自己的群昵称，不能使用「所有人」或「全体成员」。'
  return ''
}
const normalize = (input: Rule): Rule => ({ ...initial, ...input, policy: overrides(input.policy) })
const same = (a: Rule, b: Rule) =>
  (Object.keys(initial) as (keyof Rule)[]).every((k) =>
    k === 'policy'
      ? JSON.stringify(overrides(a.policy)) === JSON.stringify(overrides(b.policy))
      : a[k] === b[k],
  )
const err = (e: unknown) => (e instanceof Error ? e.message : '请求失败，请重新核对状态')

function checkGroup(live: Live | null) {
  if (!live) return '等待微信桌面连接'
  if (!live.logged_in) return '请先登录微信'
  if (!live.group || !live.active) return '请先在微信中打开目标群'
  const matches = live.sessions.filter((s) => s.name === live.active)
  if (matches.length !== 1 || matches[0].duplicate || !matches[0].selected || !live.verified)
    return '无法唯一确认当前群，请核对群标题与选中会话'
  if (live.searching || live.popup) return '请先退出微信搜索或关闭弹窗'
  if (!live.focused || !live.editable) return '请选择微信聊天窗口并检查消息输入框'
  if (live.draft) return '微信已有草稿，请先手动处理'
  return ''
}

function usePolicy(chat: string, overview: unknown) {
  const [state, setState] = useState<{ chat: string; policy?: Policy; error?: string }>({ chat: '' })
  useEffect(() => {
    if (!chat) {
      setState({ chat: '' })
      return
    }
    let active = true
    api<Policy>('/v1/policy?chat=' + encodeURIComponent(chat))
      .then((policy) => {
        if (active) setState({ chat, policy })
      })
      .catch((error) => {
        if (active) setState({ chat, error: err(error) })
      })
    return () => {
      active = false
    }
  }, [chat, overview])
  return state.chat === chat ? state : { chat }
}

function policyBlock(policy: Policy) {
  if (policy.sender_enabled) return '请先在「接话策略」中关闭其他自动发送器。'
  if (!policy.agent_enabled) return 'Agent 分析已关闭，请在「人格设置」中开启。'
  if (policy.paused !== false) return '接话已暂停，请先在「接话策略」中核对维护暂停状态。'
  if (!policy.allowed) return '此群不在允许范围内或缺少群标识，请在「接话策略」中核对目标群。'
  return ''
}
const acceptsOrdinary = (policy: Policy) => policy.auto_reply_enabled && policy.enabled !== false

function limitLabel(n: number, unit: string) {
  return n > 0 ? n + ' ' + unit : '不限'
}

function PolicyDetails({
  policy,
  customized,
  chat,
  error,
  refresh,
}: {
  policy?: Policy
  customized: boolean
  chat: string
  error?: string
  refresh: () => void
}) {
  return (
    <section className="au-policy" aria-label="目标群策略">
      <div className="au-head">
        <h3>当前生效策略</h3>
      </div>
      {!chat ? (
        <p className="au-mode-hint">选择目标群后，查看这个群使用的人格、评分门槛和回复频率。</p>
      ) : error ? (
        <p className="au-warning" role="alert">
          {error}
          <button type="button" onClick={refresh}>
            重试
          </button>
        </p>
      ) : !policy ? (
        <p className="au-mode-hint" role="status">
          正在读取目标群策略…
        </p>
      ) : (
        <>
          <div className="au-persona">
            <div className="au-head">
              <h3>
                <Bot size={18} />
                {policy.agent_name || '群聊助手'}
              </h3>
              <small>
                {customized || (policy.configured && !policy.use_global) ? '单群评分策略' : '沿用全局评分'}
              </small>
            </div>
            <p>{policy.persona_text || policy.personality || '未填写人格提示词'}</p>
            {policy.instruction && <p>本群补充 · {policy.instruction}</p>}
            <small>别名 · {policy.aliases?.join('、') || '未设置'}</small>
            {policy.persona_text && <small>正在使用本群完整人格</small>}
            {policy.persona_id && <small>已指定本群人格卡</small>}
            <small>风格改写 · {policy.style_enabled ? '已开启' : '已关闭'}</small>
          </div>
          <dl className="au-facts">
            <div>
              <dt>评分门槛</dt>
              <dd>
                {policy.mode_label || policy.mode} · {policy.threshold} 分
              </dd>
            </div>
            <div>
              <dt>回复范围</dt>
              <dd>{acceptsOrdinary(policy) ? '提及或评分达标' : '仅被提及时'}</dd>
            </div>
            <div>
              <dt>轮询间隔</dt>
              <dd>{policy.poll_interval_seconds} 秒</dd>
            </div>
            <div>
              <dt>语义判断</dt>
              <dd>
                {policy.semantic
                  ? (policy.semantic_low ?? 20) + '–' + (policy.semantic_high ?? 64) + ' 分 · ≥ ' + (policy.semantic_confidence_pct ?? 75) + '%'
                  : '关闭'}
              </dd>
            </div>
            <div>
              <dt>连续对话</dt>
              <dd>{policy.followup_seconds ? policy.followup_seconds + ' 秒' : '关闭'}</dd>
            </div>
            <div>
              <dt>自动发送延时</dt>
              <dd>
                {policy.send_delay_min_seconds === policy.send_delay_max_seconds
                  ? policy.send_delay_min_seconds
                  : policy.send_delay_min_seconds + '–' + policy.send_delay_max_seconds}{' '}
                秒
              </dd>
            </div>
            <div>
              <dt>话题与对象判断</dt>
              <dd>
                {policy.topic_check === false ? '关闭' : '开启'} ·{' '}
                {policy.address_check === false ? '关闭' : '开启'}
              </dd>
            </div>
            <div>
              <dt>时间衰减</dt>
              <dd>{policy.time_decay === false ? '关闭' : '开启'}</dd>
            </div>
            <div>
              <dt>回复长度</dt>
              <dd>{lengths[policy.reply_length ?? 'balanced']}</dd>
            </div>
            <div>
              <dt>按字数调整延时</dt>
              <dd>
                {policy.dynamic_delay === false ? '关闭' : (policy.typing_ms_per_char ?? 90) + ' 毫秒 / 字'}
              </dd>
            </div>
          </dl>
          <div className="au-caps">
            <table aria-label="本群回复频率">
              <thead>
                <tr>
                  <th scope="col">回复方式</th>
                  <th scope="col">间隔</th>
                  <th scope="col">每小时</th>
                  <th scope="col">连续</th>
                </tr>
              </thead>
              <tbody>
                <tr>
                  <th scope="row">主动接话</th>
                  <td>{limitLabel(policy.min_interval_seconds, '秒')}</td>
                  <td>{limitLabel(policy.hourly_limit, '次')}</td>
                  <td>{limitLabel(policy.streak_limit, '次')}</td>
                </tr>
                <tr>
                  <th scope="row">被动回复</th>
                  <td>{limitLabel(policy.passive_min_interval_seconds ?? 0, '秒')}</td>
                  <td>{limitLabel(policy.passive_hourly_limit ?? 0, '次')}</td>
                  <td>{limitLabel(policy.passive_streak_limit ?? 12, '次')}</td>
                </tr>
              </tbody>
            </table>
            <small>明确 @ 本人时优先回复，不受以上两类限额限制。排除、暂停与发送复核仍生效。</small>
          </div>
          {policyBlock(policy) && (
            <p className="au-warning" role="alert">
              <CircleAlert size={15} />
              {policyBlock(policy)}
            </p>
          )}
        </>
      )}
      <div className="au-policy-links">
        <a href="#persona">
          人格设置
          <ArrowUpRight size={14} />
        </a>
        <a href="#talk">
          接话策略
          <ArrowUpRight size={14} />
        </a>
      </div>
      <small>这里只显示已保存的策略。未保存的修改可在「接话模拟」中试用。</small>
    </section>
  )
}

const reasons: Record<string, string> = {
  score_below_threshold: '评分未达门槛',
  below_threshold: '评分未达门槛',
  threshold_met: '评分达到门槛',
  mentioned: '消息提到了机器人',
  mentions_only: '只在被提及时接话',
  excluded_member: '已排除此成员',
  min_interval: '未达到最小回复间隔',
  hourly_limit: '已达到每小时上限',
  streak_limit: '已达到连续回复上限',
}
const lanes = { direct: '@ 本人', passive: '被动回复', active: '主动接话' }
const topics: Record<string, string> = { same: '延续话题', new: '切换话题', unclear: '话题待确认' }
const addressees: Record<string, string> = {
  assistant: '问助手',
  group: '问全群',
  other: '问其他成员',
  unclear: '对象不明确',
}
const stages: Record<string, string> = {
  strong: '强关联',
  recent: '近期话题',
  weak: '弱关联',
  explicit: '仅明确关联',
  reset: '新话题',
}
const sources: Record<string, string> = {
  addressee: '对话对象判断',
  topic: '话题判断',
  addressed: '对话对象判断',
  addressed_elsewhere: '转向其他人',
  closure: '结束对话',
  closing: '结束对话',
  passive: '被动回复',
  active: '主动接话',
  direct: '@ 本人',
  ignore: '跳过处理',
  mention: '明确点名',
  self_mention: '@ 本人',
  semantic: '语义判断',
  model: '模型判断',
  score: '规则评分',
  scoring: '规则评分',
  rules: '规则评分',
  rule: '规则评分',
  followup: '连续对话',
  limit: '频率限制',
  frequency: '频率限制',
  safety: '安全检查',
}
function DecisionTags({ decision }: { decision: Decision }) {
  const confidence = decision.confidence
  const tags = [
    decision.lane && decision.source !== 'ignore' && lanes[decision.lane],
    decision.source && (sources[decision.source] || decision.source),
    typeof confidence === 'number' &&
      (confidence > 0 || decision.source === 'semantic') &&
      '置信度 ' + Math.round(confidence <= 1 ? confidence * 100 : confidence) + '%',
    decision.followup && '连续对话',
    decision.addressee && addressees[decision.addressee],
    decision.topic && topics[decision.topic],
    decision.context_stage && stages[decision.context_stage],
    typeof decision.context_age === 'number' &&
      decision.context_age >= 0 &&
      '距上轮 ' + decision.context_age + ' 秒',
  ]
  return (
    <div className="au-tags">
      {[...new Set(tags.filter(Boolean))].map((tag) => (
        <span key={String(tag)}>{tag}</span>
      ))}
    </div>
  )
}

function History({ chat, checked }: { chat: string; checked?: string }) {
  const [open, setOpen] = useState(false)
  const [retry, setRetry] = useState(0)
  const [items, setItems] = useState<Decision[]>()
  const [error, setError] = useState('')
  useEffect(() => {
    if (!open || !chat) return
    let active = true
    api<{ items: Decision[] }>('/v1/decisions?chat=' + encodeURIComponent(chat))
      .then((data) => {
        if (!active) return
        setItems(data.items.filter((row) => row.chat === chat))
        setError('')
      })
      .catch(() => {
        if (active) setError('判定记录暂时无法读取，请稍后重试。')
      })
    return () => {
      active = false
    }
  }, [chat, checked, retry, open])
  if (!chat) return null
  return (
    <details className="panel au-card au-history" onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>本群判定记录</summary>
      <small>最近 30 天内的 60 条判定，不含聊天正文。实际投递请查看「运行日志 → 投递记录」。</small>
      {error ? (
        <p className="au-warning" role="alert">
          {error}
          <button type="button" onClick={() => setRetry((n) => n + 1)}>
            重试
          </button>
        </p>
      ) : !items ? (
        <p>正在读取…</p>
      ) : items.length ? (
        <ol>
          {items.map((d, i) => (
            <li key={d.time + i}>
              <div className="au-head">
                <strong data-reply={d.decision === 'reply'}>
                  {d.decision === 'reply' ? '建议回复' : '跳过'}
                </strong>
                <small>{timeLabel(d.time)}</small>
              </div>
              <p>{reasons[d.reason] || d.reason || '未记录理由'}</p>
              <DecisionTags decision={d} />
            </li>
          ))}
        </ol>
      ) : (
        <p>还没有本群判定记录。</p>
      )}
    </details>
  )
}

function LastDecision({
  decision,
  chat,
  simulation = false,
}: {
  decision?: Decision
  chat: string
  simulation?: boolean
}) {
  const relevant = !!decision && (simulation || (decision.chat === chat && !!chat))
  const reply = decision?.decision === 'reply'
  return (
    <section className={simulation ? 'au-decision au-result' : 'panel au-card au-decision'}>
      <div className="au-head">
        <h3>
          <Activity size={17} />
          {simulation ? '模拟结果' : '上次判定'}
        </h3>
        {relevant && !simulation && <small>{timeLabel(decision.time)}</small>}
      </div>
      {relevant ? (
        <>
          <div className="au-verdict" data-reply={reply}>
            <strong>{reply ? '建议回复' : '跳过'}</strong>
            <span>
              {decision.mode_label} · {decision.score == null ? '未评分' : '得分 ' + decision.score} / 门槛{' '}
              {decision.threshold ?? '—'}
            </span>
          </div>
          <p>{reasons[decision.reason] || decision.reason || (reply ? '满足接话条件' : '未满足接话条件')}</p>
          <DecisionTags decision={decision} />
          {simulation && decision.preview_reply && (
            <div className="au-preview" role="status">
              <small>
                回复预览 · 未发送{' '}
                {typeof decision.send_delay_seconds === 'number' &&
                  `· 预计等待 ${decision.send_delay_seconds.toFixed(1)} 秒`}
              </small>
              <p>{decision.preview_reply}</p>
            </div>
          )}
          {!!decision.hits?.length && (
            <ul>
              {decision.hits.map(({ name, score }, i) => (
                <li key={i}>
                  <span>{name}</span>
                  <b>
                    {score > 0 && '+'}
                    {score}
                  </b>
                </li>
              ))}
            </ul>
          )}
        </>
      ) : (
        <p>{chat ? '这个群暂无判定记录' : '选择目标群后查看判定结果'}</p>
      )}
    </section>
  )
}

function Simulator({ rule, blocked }: { rule: Rule; blocked: boolean }) {
  const [sender, setSender] = useState('群成员')
  const [text, setText] = useState('')
  const [semantic, setSemantic] = useState(false)
  const [preview, setPreview] = useState(false)
  const [recent, setRecent] = useState(false)
  const [custom, setCustom] = useState(false)
  const [before, setBefore] = useState('怎么把 Excel 的两列内容合并？')
  const [answer, setAnswer] = useState('可以用 & 把两个单元格的内容连接起来。')
  const [beforeSender, setBeforeSender] = useState('')
  const [age, setAge] = useState('20')
  const seconds = Number(age)
  const [busy, setBusy] = useState(false)
  const [result, setResult] = useState<{ key: string; decision?: Decision; error?: string }>()
  const input = {
    chat: rule.chat,
    sender: sender.trim(),
    text: text.trim(),
    policy: overrides(rule.policy),
    self_name: rule.self_name || '',
    semantic,
    ...(preview ? { preview: true } : {}),
    ...(recent
      ? { use_recent: true }
      : custom
        ? {
            recent: [
              {
                text: before.trim(),
                sender: beforeSender.trim() || sender.trim(),
                age_seconds: seconds,
                is_self_message: false,
              },
              { text: answer.trim(), sender: '', age_seconds: seconds, is_self_message: true },
            ],
          }
        : {}),
  }
  const key = JSON.stringify(input)
  const invalid =
    (custom &&
      (!age ||
        !Number.isInteger(seconds) ||
        seconds < 0 ||
        seconds > 86400 ||
        !before.trim() ||
        !answer.trim() ||
        Array.from(beforeSender.trim()).length > 128 ||
        Array.from(before.trim()).length > 500 ||
        Array.from(answer.trim()).length > 500)) ||
    !input.chat ||
    !input.sender ||
    !input.text ||
    /[\r\n]/.test(input.text) ||
    Array.from(input.text).length > 2000 ||
    Array.from(input.sender).length > 128
  async function run() {
    if (invalid || busy || blocked) return
    setBusy(true)
    setResult(undefined)
    try {
      const data = await api<Decision>('/v1/simulate', input)
      setResult({ key, decision: data })
    } catch (e) {
      setResult({ key, error: err(e) })
    } finally {
      setBusy(false)
    }
  }
  return (
    <section className="panel au-card au-sim">
      <div className="au-head">
        <h3>
          <Play size={16} />
          接话模拟
        </h3>
        <small>不会发到微信</small>
      </div>
      <p>试用当前编辑的群策略，不会保存。可自定义上轮对话，比较追问、转向他人和切换话题。</p>
      <label>
        模拟发言人
        <input className="input" value={sender} onChange={(e) => setSender(e.target.value)} />
      </label>
      <label>
        模拟消息
        <textarea
          className="input"
          aria-label="模拟消息"
          rows={3}
          placeholder="例如，今天谁负责交接？"
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
      </label>
      <label className="au-check">
        <input
          type="checkbox"
          checked={recent}
          onChange={(e) => {
            setRecent(e.target.checked)
            if (e.target.checked) setCustom(false)
          }}
        />
        带入本群最近对话，模拟连续追问
      </label>
      <label className="au-check">
        <input
          type="checkbox"
          checked={custom}
          onChange={(e) => {
            setCustom(e.target.checked)
            if (e.target.checked) setRecent(false)
          }}
        />
        自定义上轮对话
      </label>
      {custom && (
        <div className="au-context">
          <label>
            上轮发言人
            <input
              className="input"
              placeholder="留空表示同一人"
              value={beforeSender}
              onChange={(e) => setBeforeSender(e.target.value)}
            />
          </label>
          <label>
            上轮消息
            <textarea
              className="input"
              aria-label="上轮消息"
              rows={2}
              value={before}
              onChange={(e) => setBefore(e.target.value)}
            />
          </label>
          <label>
            助手上次回复
            <textarea
              className="input"
              aria-label="助手上次回复"
              rows={2}
              value={answer}
              onChange={(e) => setAnswer(e.target.value)}
            />
          </label>
          <label>
            距上次回复（秒）
            <input
              className="input"
              type="number"
              min={0}
              max={86400}
              step={1}
              value={age}
              onChange={(e) => setAge(e.target.value)}
            />
          </label>
          <small>
            可输入「那用宏行吗？」或「老张，合同弄好了吗？」比较判定。上轮问答采用同一时间，每条最多 500
            字，时间可设为 0 至 86400 秒。
          </small>
        </div>
      )}
      <label className="au-check">
        <input type="checkbox" checked={semantic} onChange={(e) => setSemantic(e.target.checked)} />
        允许本次调用模型做语义判断
      </label>
      {semantic && <small>本群开启语义判断后，模拟消息和选用的上下文可能交给当前模型。</small>}
      <label className="au-check">
        <input type="checkbox" checked={preview} onChange={(e) => setPreview(e.target.checked)} />
        建议回复时调用当前模型预览措辞
      </label>
      {preview && <small>按本群人格、选用的对话和可用记忆生成示例。模拟不操作微信，也不消耗接话额度。</small>}
      {input.text && invalid && input.chat && (
        <small>请检查对话内容和时间。发言人最多 128 字，模拟消息最多 2000 字且不能换行。</small>
      )}
      <button type="button" className="btn" disabled={busy || blocked || invalid} onClick={run}>
        {busy ? '判定中…' : '模拟判定'}
      </button>
      {result?.key === key &&
        (result.error ? (
          <p className="au-warning" role="alert">
            {result.error}
          </p>
        ) : (
          <LastDecision decision={result.decision} chat={rule.chat} simulation />
        ))}
    </section>
  )
}

function Drafts({ chat, checked, notify }: { chat: string; checked: string; notify: Notify }) {
  const [rows, setRows] = useState<Draft[]>([])
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState('')
  const [reload, setReload] = useState(0)
  useEffect(() => {
    if (!chat) return
    let live = true
    setLoading(true)
    api<{ items: Draft[] }>('/v1/records?chat=' + encodeURIComponent(chat) + '&limit=100')
      .then((data) => {
        if (!live) return
        setError('')
        setRows(data.items.filter((r) => r.kind === 'draft' && r.chat === chat).slice(0, 5))
      })
      .catch((e) => {
        if (live) setError(err(e))
      })
      .finally(() => {
        if (live) setLoading(false)
      })
    return () => {
      live = false
    }
  }, [chat, checked, reload])
  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text)
      notify('草稿已复制')
    } catch {
      notify('无法访问剪贴板，请选中文字复制', true)
    }
  }
  return (
    <section className="panel au-card au-drafts">
      <div className="au-head">
        <h3>最近草稿</h3>
        <button
          className="au-refresh"
          type="button"
          disabled={loading || !chat}
          onClick={() => setReload((r) => r + 1)}
          aria-label="刷新草稿"
        >
          <RefreshCw size={15} className={loading ? 'au-spin' : ''} />
        </button>
      </div>
      {chat && <p className="au-draft-chat">{chat} · 从最近 100 条记录中选取</p>}
      {error ? (
        <p className="au-warning" role="alert">
          {error}
        </p>
      ) : rows.length ? (
        <ol>
          {rows.map((r) => (
            <li key={r.id}>
              <div>
                <time dateTime={r.time}>{timeLabel(r.time)}</time>
                <button onClick={() => copy(r.text)} type="button">
                  <Copy size={13} />
                  复制
                </button>
              </div>
              <p>{r.text}</p>
            </li>
          ))}
        </ol>
      ) : (
        <div className="au-empty">
          <FileText size={25} />
          {!chat ? '选择目标群后查看草稿' : loading ? '正在读取草稿…' : '这个群还没有回复草稿'}
        </div>
      )}
      {rows.length > 0 && <small>自动发送也会保留草稿，请在投递记录中核对发送结果。</small>}
    </section>
  )
}

export function Automation({ live, overview, onChange, notify }: Props) {
  const [index, setIndex] = useState<RuleList>()
  const [indexError, setIndexError] = useState('')
  const [selected, setSelected] = useState('')
  const sequence = useRef(0)
  const removed = useRef('')
  const rules = index?.rules ?? []
  const first =
    rules.find((r) => r.chat === overview?.rule?.chat) ||
    rules[0] ||
    (overview?.rule && (!removed.current || removed.current !== overview.rule.chat)
      ? normalize(overview.rule)
      : { ...initial, strategy: 'persona' as const })
  const remote = selected
    ? rules.find((r) => r.chat === selected) || { ...initial, chat: selected, strategy: 'persona' as const }
    : first
  const known = !!index && modes.some((m) => m.id === remote.mode)
  const activeCount = rules.filter((r) => r.mode !== 'off').length
  const [saved, setSaved] = useState<Rule>(remote)
  const [edit, setEdit] = useState<Rule>(saved)
  // A blank input is invalid. Only this explicit switch or a persisted empty
  // trigger opts into processing ordinary group messages.
  const [withoutTrigger, setWithoutTrigger] = useState(saved.trigger === '')
  const previousTrigger = useRef(saved.trigger || initial.trigger)
  const [conflict, setConflict] = useState(false)
  const [pending, setPending] = useState<'save' | 'stop' | 'all' | 'remove' | ''>('')
  const [confirmation, setConfirmation] = useState('')
  const [error, setError] = useState('')
  const last = useRef(saved)
  const dialog = useRef<HTMLDialogElement>(null)
  const persona = edit.strategy === 'persona'
  const isNew = !!edit.chat && !rules.some((r) => r.chat === edit.chat)
  // Don't persist a partially edited trigger as an opt-in to every message.
  const candidate: Rule = persona
    ? {
        ...saved,
        strategy: 'persona',
        mode: edit.mode,
        chat: edit.chat,
        self_name: edit.self_name || '',
        policy: overrides(edit.policy),
      }
    : { ...edit, self_name: edit.chat === saved.chat ? saved.self_name : '', policy: overrides(saved.policy) }
  const dirty = isNew || !same(candidate, saved) || (!persona && withoutTrigger !== (saved.trigger === ''))
  const { policy, error: policyError } = usePolicy(persona ? edit.chat : '', overview)
  const policyVersion = JSON.stringify(policy)
  const policyUnavailable = persona && edit.mode !== 'off' && (!policy || !!policyBlock(policy))
  const monitor =
    index?.monitors?.[edit.chat] ?? (edit.chat === overview?.rule?.chat ? overview?.monitor : undefined)
  const groupError = checkGroup(live)
  const targetReady = !groupError && live?.active === edit.chat
  const models = overview?.models
  const activeModel = models?.profiles?.find((m: { id: string }) => m.id === models.active_id)
  const checkModel = models && !activeModel?.configured
  const mode = modes.find((m) => m.id === edit.mode) ?? modes[0]
  const nameError = persona ? selfNameError(edit.self_name) : ''
  const fieldsError = persona
    ? nameError || overrideError(candidate.policy)
    : !withoutTrigger && !validTrigger(edit.trigger)
      ? '触发词需为 2 到 32 个字，首尾不能包含空格。'
      : !Number.isInteger(edit.cooldown) || edit.cooldown < 30 || edit.cooldown > 3600
        ? '请输入 30 到 3600 之间的整数秒数。'
        : ''
  const blocking =
    indexError ||
    (conflict
      ? '规则已在其他窗口更新。请取消编辑，再核对最新设置。'
      : fieldsError ||
        (!edit.chat && '请在微信中打开目标群，然后选择「使用当前群」。') ||
        (edit.mode !== 'off' &&
          (groupError ||
            (!targetReady && '请选择已核对的当前群') ||
            (checkModel && '请先在模型管理中配置当前模型'))) ||
        '')

  useEffect(() => {
    if (!overview || pending) return
    const id = ++sequence.current
    api<RuleList>('/v1/rules')
      .then((data) => {
        if (sequence.current !== id) return
        const list = data.rules.filter((r) => r.chat).map(normalize)
        if (!list.length && overview.rule?.chat && removed.current !== overview.rule.chat)
          list.push(normalize(overview.rule))
        if (list.length)
          setSelected(
            (current) =>
              current ||
              (list.some((r) => r.chat === overview.rule?.chat) ? overview.rule.chat : list[0].chat),
          )
        setIndex({ rules: list, monitors: data.monitors || {} })
        setIndexError('')
      })
      .catch((e) => {
        if (sequence.current === id) setIndexError('群规则同步失败，请刷新核对。' + err(e))
      })
    return () => {
      sequence.current++
    }
  }, [overview, pending])

  // A refresh may update the activity indicator, but must not silently replace
  // an unsaved rule or retarget the editor when someone switches chats.
  useEffect(() => {
    if (!known || pending || same(last.current, remote)) return
    last.current = remote
    setSelected(remote.chat)
    setSaved(remote)
    if (dirty && !same(candidate, remote)) setConflict(true)
    else {
      setEdit(remote)
      setWithoutTrigger(remote.trigger === '')
      setConflict(false)
    }
    dialog.current?.close()
    setConfirmation('')
  }, [remote, known, pending, dirty, candidate])
  useEffect(() => {
    if (!known || !targetReady) dialog.current?.close()
  }, [known, targetReady])
  useEffect(() => {
    // If the policy changes, the operator needs to review the new terms.
    dialog.current?.close()
  }, [policyVersion])

  function patch(changes: Partial<Rule>) {
    setEdit((prev) => ({ ...prev, ...changes }))
    setError('')
    setConfirmation('')
  }
  function selectRule(rule: Rule, force = false) {
    if (!force && dirty && !window.confirm('切换群聊会放弃当前未保存的修改，继续吗？')) return
    dialog.current?.close()
    setSelected(rule.chat)
    last.current = rule
    setSaved(rule)
    setEdit(rule)
    setWithoutTrigger(rule.trigger === '')
    previousTrigger.current = rule.trigger || initial.trigger
    setConflict(false)
    setError('')
    setConfirmation('')
  }
  function useCurrent() {
    if (!live || groupError) return
    const existing = rules.find((r) => r.chat === live.active)
    if (existing) selectRule(existing)
    else if (!edit.chat) patch({ chat: live.active, self_name: '' })
    else selectRule({ ...initial, chat: live.active, strategy: 'persona' })
  }
  function reset() {
    if (isNew) {
      selectRule(first, true)
      return
    }
    setConflict(false)
    setWithoutTrigger(saved.trigger === '')
    patch(saved)
  }
  function toggleTrigger(skip: boolean) {
    if (skip && validTrigger(edit.trigger)) previousTrigger.current = edit.trigger
    setWithoutTrigger(skip)
    patch({ trigger: skip ? '' : previousTrigger.current })
  }
  async function save(stop = false) {
    if (pending || (!stop && (!known || !dirty || blocking || policyUnavailable))) return
    const next: Rule = stop ? { ...saved, mode: 'off' } : candidate
    if (next.mode === 'auto' && (!dialog.current?.open || confirmation !== next.chat)) return
    setPending(stop ? 'stop' : 'save')
    setError('')
    dialog.current?.close()
    setConfirmation('')
    try {
      const body = { rule: next, confirm_chat: next.mode === 'auto' ? confirmation : undefined }
      const data = await api<{ rule: Rule }>('/v1/rule', body)
      if (!data.rule || !same(normalize(data.rule), next))
        throw new Error('服务返回的规则与提交内容不同，请刷新核对。')
      const confirmed = normalize(data.rule)
      if (removed.current === confirmed.chat) removed.current = ''
      setIndex({
        rules: rules.some((r) => r.chat === confirmed.chat)
          ? rules.map((r) => (r.chat === confirmed.chat ? confirmed : r))
          : [...rules, confirmed],
        monitors: index?.monitors || {},
      })
      selectRule(confirmed, true)
      notify(next.mode === 'off' ? '接话已关闭' : next.mode === 'draft' ? '已启用草稿模式' : '已启用自动发送')
    } catch (e) {
      setError(err(e))
      notify(stop ? '未确认已关闭，请立即核对接话状态' : err(e), true)
    } finally {
      setPending('')
      onChange()
    }
  }
  async function manage(action: 'all' | 'remove') {
    if (pending) return
    const remove = action === 'remove'
    if (
      remove &&
      (isNew ||
        saved.mode !== 'off' ||
        !saved.chat ||
        !window.confirm('删除「' + saved.chat + '」的接话规则和本群独立设置？'))
    )
      return
    setPending(action)
    try {
      const result = await api<{ rules?: Rule[] }>(
        remove ? '/v1/remove-rule' : '/v1/stop-all',
        remove ? { chat: saved.chat } : {},
      )
      if (remove) removed.current = saved.chat
      const updated =
        result.rules?.map(normalize) ??
        (remove
          ? rules.filter((r) => r.chat !== saved.chat)
          : rules.map((r) => ({ ...r, mode: 'off' as const })))
      setIndex({ rules: updated, monitors: {} })
      selectRule(
        updated.find((r) => r.chat === saved.chat) || updated[0] || { ...initial, strategy: 'persona' },
        true,
      )
      notify(remove ? '已删除本群规则' : '所有群接话已停止')
    } catch (e) {
      notify((remove ? '删除失败，' : '未确认全部停止，') + err(e), true)
    } finally {
      setPending('')
      onChange()
    }
  }
  function apply() {
    if (edit.mode !== 'auto') return void save()
    setConfirmation('')
    dialog.current?.showModal()
  }

  const running = saved.mode !== 'off'
  const status = running ? (same(saved, remote) && monitor?.status) || '等待核对当前群' : '接话已关闭'
  return (
    <div className="au-root">
      <section className="panel au-card au-list" aria-label="群接话列表">
        <div className="au-head">
          <h3>
            <UsersRound size={18} />
            管理群聊{' '}
            <small>
              {activeCount} / {rules.length} 已启用
            </small>
          </h3>
          <button
            className="btn au-stop"
            type="button"
            disabled={!!pending || (!activeCount && !indexError)}
            onClick={() => manage('all')}
          >
            <OctagonPause size={15} />
            {pending === 'all' ? '正在停止…' : '全部停止'}
          </button>
        </div>
        <p>
          请让受管群留在微信会话列表中。其他群出现新消息时，工作台会切换到该群核对，遇到手动操作、草稿或弹窗时暂停。
        </p>
        {!!rules.length && (
          <div className="au-roster">
            {rules.map((r) => (
              <button
                key={r.chat}
                type="button"
                aria-pressed={r.chat === edit.chat}
                aria-label={'管理 ' + r.chat}
                disabled={!!pending}
                onClick={() => {
                  if (r.chat !== edit.chat) selectRule(r)
                }}
              >
                <strong>{r.chat}</strong>
                <small data-mode={r.mode}>
                  {modes.find((m) => m.id === r.mode)?.label} ·{' '}
                  {r.strategy === 'persona' ? '人格与评分' : '简单规则'}
                </small>
                {r.mode !== 'off' && index?.monitors[r.chat]?.status && (
                  <small>{index.monitors[r.chat].status}</small>
                )}
              </button>
            ))}
          </div>
        )}
        {indexError && (
          <p role="alert" className="au-warning">
            {indexError}
            <button type="button" onClick={onChange}>
              刷新
            </button>
          </p>
        )}
      </section>
      <section className="panel au-status" aria-label="接话状态">
        <div className={'au-pulse' + (running ? ' is-live' : '')}>
          <Activity size={21} />
        </div>
        <div className="au-state" role="status">
          <strong>{known ? status : '正在核对接话状态'}</strong>
          <span>
            {running && (
              <>
                {saved.mode === 'auto' ? '自动发送' : '仅生成草稿'} · {saved.chat} ·{' '}
                {saved.strategy === 'persona' ? '人格与评分' : saved.trigger === '' ? '无需触发词' : '触发词'}
                {monitor?.checked && ' · 上次检查 ' + timeLabel(monitor.checked)}
              </>
            )}
            {!running && (edit.chat || '在微信中打开要管理的群聊')}
          </span>
        </div>
        <button
          className="btn au-stop"
          type="button"
          disabled={!!pending || !running}
          onClick={() => save(true)}
        >
          <OctagonPause size={16} />
          {pending === 'stop' ? '正在停止…' : '立即停止'}
        </button>
      </section>

      <div className="au-grid">
        <section className="panel au-card au-editor">
          <div className="au-head">
            <h3>{isNew ? '新群规则' : '接话规则'}</h3>
            {saved.chat && !isNew && !running && (
              <button
                type="button"
                className="au-remove"
                disabled={!!pending || dirty || !!indexError}
                onClick={() => manage('remove')}
              >
                <Trash2 size={14} />
                删除规则
              </button>
            )}
          </div>
          <fieldset disabled={!!pending || !known}>
            <div className="au-modes" role="group" aria-label="选择接话模式">
              {modes.map(({ id, label, icon: Icon }) => (
                <button
                  key={id}
                  aria-pressed={edit.mode === id}
                  type="button"
                  onClick={() => patch({ mode: id })}
                >
                  <Icon size={16} />
                  {label}
                </button>
              ))}
            </div>
            <p className={'au-mode-hint' + (edit.mode === 'auto' ? ' au-caution' : '')}>{mode.hint}</p>

            <div className="au-target">
              <strong>目标群</strong>
              <div className="au-group">
                <span>
                  <UsersRound size={19} />
                </span>
                <div>
                  <b>{edit.chat || '尚未选择'}</b>
                  <small>
                    {groupError || (targetReady ? '与微信当前群一致' : '当前打开 · ' + live?.active)}
                  </small>
                </div>
                {targetReady ? (
                  <span className="au-ok">
                    <Check size={14} />
                    已核对
                  </span>
                ) : (
                  <button type="button" className="btn" disabled={!!groupError || !live} onClick={useCurrent}>
                    使用当前群
                  </button>
                )}
              </div>
            </div>

            <div className="au-strategies" role="group" aria-label="选择接话策略">
              <button type="button" aria-pressed={persona} onClick={() => patch({ strategy: 'persona' })}>
                <Bot size={17} />
                人格与评分
              </button>
              <button type="button" aria-pressed={!persona} onClick={() => patch({ strategy: 'simple' })}>
                <SlidersHorizontal size={16} />
                简单规则
              </button>
            </div>
            {persona ? (
              <>
                <div className="au-self-name">
                  <div className="au-head">
                    <label htmlFor="au-self-name">我在本群的昵称</label>
                    <small>选填 · {Array.from(edit.self_name || '').length} / 64</small>
                  </div>
                  {/* Retain pasted newlines for validation instead of silently joining two names. */}
                  <textarea
                    id="au-self-name"
                    className="input"
                    rows={1}
                    wrap="off"
                    disabled={!edit.chat}
                    autoComplete="off"
                    placeholder={edit.chat ? '填写本群名片中的昵称，不含 @' : '请先选择目标群'}
                    aria-invalid={!!nameError}
                    aria-describedby={nameError ? 'au-self-error' : 'au-self-help'}
                    value={edit.self_name ?? ''}
                    onChange={(e) => patch({ self_name: e.target.value })}
                  />
                  {nameError && (
                    <p id="au-self-error" className="au-warning" role="alert">
                      {nameError}
                    </p>
                  )}
                  <small id="au-self-help">
                    只用于匹配明确 @
                    本人的消息，单独提到昵称不算点名。群名片变更后请在这里更新。留空也可启用，普通提问按本群评分策略处理。
                  </small>
                </div>
                <GroupPolicy
                  key={edit.chat}
                  chat={edit.chat}
                  value={edit.policy}
                  onChange={(policy) => patch({ policy })}
                />
              </>
            ) : (
              <>
                <div className="au-trigger-option" data-enabled={withoutTrigger}>
                  <label>
                    <input
                      type="checkbox"
                      checked={withoutTrigger}
                      onChange={(e) => toggleTrigger(e.target.checked)}
                    />
                    无需触发词
                  </label>
                  {withoutTrigger && (
                    <p role="status">
                      仅识别该群其他成员的单行文字，普通消息也会触发回复。冷却期内的新消息会跳过。
                    </p>
                  )}
                </div>
                <div className="au-fields">
                  <label>
                    触发词
                    <input
                      className="input"
                      value={edit.trigger}
                      disabled={withoutTrigger}
                      autoComplete="off"
                      placeholder={withoutTrigger ? '无需触发词' : '2–32 个字'}
                      onChange={(e) => patch({ trigger: e.target.value })}
                    />
                  </label>
                  <label>
                    冷却时间（秒）
                    <input
                      className="input"
                      type="number"
                      min={30}
                      max={3600}
                      step={1}
                      value={edit.cooldown || ''}
                      onChange={(e) => patch({ cooldown: Number(e.target.value) })}
                    />
                  </label>
                </div>
                <div className="au-sample">
                  示例 {!withoutTrigger && <span>{edit.trigger || '触发词'}</span>} 今天有哪些交接事项？
                </div>
                <label className="au-instruction">
                  <span>
                    回复要求 <small>{edit.instruction.length} / 1200</small>
                  </span>
                  <textarea
                    className="input"
                    rows={4}
                    maxLength={1200}
                    value={edit.instruction}
                    placeholder="例如，先回答问题，再列出下一步。不确定的事项请提醒对方核实。"
                    onChange={(e) => patch({ instruction: e.target.value })}
                  />
                </label>
              </>
            )}
          </fieldset>
          {(error || (blocking && blocking !== nameError && !indexError)) && (
            <p className="au-warning" role="alert">
              <CircleAlert size={15} />
              {error || blocking}
            </p>
          )}
          <div className="au-actions">
            <span>{!known ? '等待同步' : dirty ? '有未保存的修改' : '已与当前设置同步'}</span>
            <button
              className="btn"
              type="button"
              disabled={!!pending || (!dirty && !conflict)}
              onClick={reset}
            >
              取消编辑
            </button>
            <button
              className="btn primary"
              type="button"
              disabled={!!pending || !dirty || !known || !!blocking || policyUnavailable}
              onClick={apply}
            >
              {pending === 'save' ? (
                <>
                  <LoaderCircle className="au-spin" size={15} />
                  正在保存
                </>
              ) : edit.mode === 'auto' ? (
                '核对并开启'
              ) : (
                '保存规则'
              )}
            </button>
          </div>
        </section>
        <div className="au-side">
          {persona && (
            <>
              <div className="panel au-card">
                <PolicyDetails
                  policy={policy}
                  chat={edit.chat}
                  error={policyError}
                  refresh={onChange}
                  customized={!!saved.policy?.mode || saved.policy?.threshold != null}
                />
              </div>
              <Simulator
                key={edit.chat}
                rule={candidate}
                blocked={!!fieldsError || !!pending || !known || !!indexError}
              />
            </>
          )}
          {persona && <LastDecision decision={monitor?.last_decision} chat={edit.chat} />}
          {persona && <History key={edit.chat} chat={edit.chat} checked={monitor?.checked} />}
          <section className="panel au-card au-guide">
            <div className="au-head">
              <h3>
                <ShieldCheck size={17} />
                接话条件
              </h3>
            </div>
            <p>
              <Bot size={15} />
              <span>当前模型</span>
              <strong>{activeModel?.name || activeModel?.model || '未配置'}</strong>
            </p>
            <ul>
              <li>启用时请先在微信中打开目标群，确保群名唯一、输入框为空。已关闭的规则可以直接删除。</li>
              <li>
                只处理最新一条能识别发件人的单行文字。
                {persona
                  ? '根据群策略判断是否接话。'
                  : withoutTrigger
                    ? '无需在消息开头加触发词。'
                    : '触发词须在开头，后面要有问题。'}
              </li>
              <li>
                {persona
                  ? '主动接话和被动回复按本群各自限额执行。模型结合本群人格和关联上下文生成回复。'
                  : '匹配的内容会交给当前模型。冷却期结束后只处理新消息。要让 @ 本人优先回复，请选「人格与评分」。'}
              </li>
            </ul>
          </section>
          <Drafts key={edit.chat} chat={edit.chat} checked={monitor?.checked ?? ''} notify={notify} />
        </div>
      </div>
      <dialog
        className="au-dialog"
        ref={dialog}
        aria-labelledby="au-confirm-title"
        onClose={() => setConfirmation('')}
      >
        <h3 id="au-confirm-title">确认开启自动发送</h3>
        <p>开启后，模型生成的回复将直接发到这个群，无需逐条确认。请再次核对完整群名。</p>
        {persona && policy ? (
          <p className="au-caution">
            {acceptsOrdinary(policy)
              ? '被提及或评分达标的普通消息都可能触发自动发送。'
              : '仅在被提及时自动接话。'}
          </p>
        ) : (
          withoutTrigger && <p className="au-caution">无需触发词。其他成员的普通单行文字也会触发自动发送。</p>
        )}
        <div className="au-summary">
          <strong>{edit.chat}</strong>
          {persona && edit.self_name && <span>匹配 @{edit.self_name}</span>}
          {persona && policy ? (
            <span>
              <Bot size={14} />
              {policy.agent_name} · {edit.policy?.mode ? activity[edit.policy.mode] : policy.mode_label} ·
              {edit.policy?.threshold != null
                ? '门槛 ' + edit.policy.threshold + ' 分'
                : edit.policy?.mode !== saved.policy?.mode || saved.policy?.threshold != null
                  ? '继承评分门槛'
                  : '门槛 ' + policy.threshold + ' 分'}
            </span>
          ) : (
            <span>
              <Clock3 size={14} />
              冷却 {edit.cooldown} 秒
            </span>
          )}
        </div>
        <label>
          请输入完整群名
          <input
            className="input"
            value={confirmation}
            autoComplete="off"
            autoFocus
            onChange={(e) => setConfirmation(e.target.value)}
          />
        </label>
        {blocking && (
          <p className="au-warning" role="alert">
            {blocking}
          </p>
        )}
        <div className="au-actions">
          <button className="btn" type="button" onClick={() => dialog.current?.close()}>
            返回修改
          </button>
          <button
            className="btn primary"
            type="button"
            disabled={
              !known ||
              !targetReady ||
              !!pending ||
              !!blocking ||
              policyUnavailable ||
              confirmation !== edit.chat
            }
            onClick={() => save()}
          >
            确认开启自动发送
          </button>
        </div>
      </dialog>
    </div>
  )
}
