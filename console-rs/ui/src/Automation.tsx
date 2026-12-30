import { useEffect, useRef, useState } from 'react'
import {
  Activity,
  AtSign,
  ChevronRight,
  History as HistoryIcon,
  MessagesSquare,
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
import './automation-desk.css'
import {
  SessionPanel,
  SessionPath,
  useDecisions,
  type DecisionDetails,
  type FeedState,
} from './AutomationSession'
import { SavedRhythm, setting } from './AutomationRhythm'
import { percentage } from './AutomationLive'
import { ExampleHistory, groupExamples, groupTags, type SourceState } from './GroupConversation'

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
export type Decision = DecisionDetails &
  Pick<Policy, 'threshold' | 'mode_label'> & {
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
type Monitor = { status?: string; checked?: string; last_decision?: Decision; source?: SourceState }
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
  if (!live.logged_in) return live.signed_out === false ? '在微信打开目标群以核对设置' : '请先登录微信'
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
        <h3>已保存的参数</h3>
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
                  ? (policy.semantic_low ?? 20) +
                    '–' +
                    (policy.semantic_high ?? 64) +
                    ' 分 · ≥ ' +
                    (policy.semantic_confidence_pct ?? 75) +
                    '%'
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
          <SavedRhythm policy={policy} />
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
  const confidence = percentage(decision)
  const tags = [
    ...groupTags(decision),
    decision.lane && decision.source !== 'ignore' && lanes[decision.lane],
    decision.source && (sources[decision.source] || decision.source),
    confidence != null && '置信度 ' + confidence + '%',
    decision.followup && '连续对话',
    decision.greeting_fallback && '模型未及时回复，已用简短招呼',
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

function History({ feed }: { feed: FeedState }) {
  const { chat, items, error, retry } = feed
  if (!chat) return null
  return (
    <details className="panel au-card au-history">
      <summary>本群判定记录</summary>
      {!error && (
        <button type="button" className="as-refresh" onClick={retry}>
          <RefreshCw size={14} aria-hidden="true" />
          刷新会话记录
        </button>
      )}
      <small>
        最近 30 天内的 60 条判定。新记录可能包含发言人和原话，请留意访问权限。实际投递请查看「运行日志 →
        投递记录」。
      </small>
      {error ? (
        <p className="au-warning" role="alert">
          {error}
          <button type="button" onClick={retry}>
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
              {decision.mode_label && decision.mode_label + ' · '}
              {decision.score == null ? '未评分' : '得分 ' + decision.score}
              {decision.threshold != null && ' / 门槛 ' + decision.threshold}
            </span>
          </div>
          <p>{reasons[decision.reason] || decision.reason || (reply ? '满足接话条件' : '未满足接话条件')}</p>
          <DecisionTags decision={decision} />
          {simulation && <SessionPath decision={decision} simulation />}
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

const scenes = [
  '分条追问',
  '换个话题',
  '转问他人',
  '公开求助',
  '群聊繁忙',
  '明确 @ 我',
  '补充任务条件',
  '含蓄追问',
  '先 @ 后提问',
  ...(Object.keys(groupExamples) as (keyof typeof groupExamples)[]),
] as const
type Scene = (typeof scenes)[number]
const isGroupScene = (key: Scene): key is keyof typeof groupExamples => Object.hasOwn(groupExamples, key)
type Sample = {
  sender: string
  text: string
  recent: boolean
  custom: boolean
  before: string
  answer: string
  beforeSender: string
  age: string
  elapsed: string
  volume: string
  multi: boolean
}
function optionalInt(value: string, limit: number) {
  return !value || (Number.isInteger(Number(value)) && Number(value) >= 0 && Number(value) <= limit)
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
  const [multi, setMulti] = useState(false)
  const [elapsed, setElapsed] = useState('')
  const [volume, setVolume] = useState('')
  const [original, setOriginal] = useState<Sample>()
  const [scene, setScene] = useState<Scene>()
  const example = scene && isGroupScene(scene) ? groupExamples[scene] : undefined
  const joined = multi ? text.split(/\r?\n/).map((t) => t.trim()) : [text.trim()]
  const maxParts = setting(rule.policy ?? {}, 'merge_max_messages')
  const canMerge = rule.policy?.merge_enabled !== false
  const setSample = (sample: Sample) => {
    setSender(sample.sender)
    setText(sample.text)
    setRecent(sample.recent)
    setCustom(sample.custom)
    setBefore(sample.before)
    setAnswer(sample.answer)
    setBeforeSender(sample.beforeSender)
    setAge(sample.age)
    setElapsed(sample.elapsed)
    setVolume(sample.volume)
    setMulti(sample.multi)
    setResult(undefined)
  }
  function choose(key: Scene) {
    setOriginal(
      (prev) =>
        prev ?? { sender, text, recent, custom, before, answer, beforeSender, age, elapsed, volume, multi },
    )
    const question = '大家好，谁能帮我看看表格里重复的数据怎么删？'
    const phrases = {
      分条追问: '那能用宏吗？\n我想一次处理好几张表',
      换个话题: '再问你个别的，手机照片怎么传到电脑？',
      转问他人: '@小陈\u2005明天开会的材料准备好了吗？',
      公开求助: question,
      群聊繁忙: question,
      补充任务条件: '一共 12 个人\n每组至少 3 人',
      含蓄追问: '我还想把周末也算进去',
      '先 @ 后提问': '@' + rule.self_name + '\n明天的分组表怎么排？',
      '明确 @ 我': '@' + rule.self_name + '\u2005现在方便帮我看下表格吗？',
    }
    const task = key === '补充任务条件' || key === '含蓄追问'
    const direct = key === '先 @ 后提问' || key === '明确 @ 我'
    const group = key === '公开求助' || key === '群聊繁忙'
    const busyAt = setting(rule.policy ?? {}, 'busy_messages_per_minute')
    const phrase = isGroupScene(key) ? groupExamples[key].text : phrases[key]
    setScene(key)
    setSample({
      sender: isGroupScene(key) ? groupExamples[key].sender : '小夏',
      text: phrase,
      recent: false,
      custom: !group && !direct && !isGroupScene(key),
      before: task ? '帮我做一张活动分组表' : '表格里两列数据怎么合并？',
      answer: task ? '有多少人，每组有什么要求？' : '可以用 & 把两列内容连起来。',
      beforeSender: '小夏',
      age: '12',
      multi: phrase.includes('\n'),
      elapsed: group ? '8' : direct ? '0' : '',
      volume: group ? String(key === '群聊繁忙' ? busyAt + 2 : 2) : '',
    })
  }
  const seconds = Number(age)
  const [busy, setBusy] = useState(false)
  const [result, setResult] = useState<{ key: string; decision?: Decision; error?: string }>()
  const input = {
    chat: rule.chat,
    sender: sender.trim(),
    text: joined.at(-1) || '',
    ...(multi ? { parts: joined } : {}),
    ...(elapsed !== '' ? { elapsed_seconds: Number(elapsed) } : {}),
    ...(volume !== '' ? { recent_per_minute: Number(volume) } : {}),
    policy: overrides(rule.policy),
    self_name: rule.self_name || '',
    semantic,
    ...(preview ? { preview: true } : {}),
    ...(example
      ? { recent: example.recent }
      : recent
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
  const multiIssue =
    multi && !canMerge
      ? '本群已关闭合并，请改为单条模拟。'
      : !multi && /[\r\n]/.test(text)
        ? '单条消息不能换行。要试多条消息，请勾选「按行模拟连发」。'
        : multi && (joined.some((line) => !line) || joined.length > maxParts)
          ? '请填写 1 至 ' + maxParts + ' 条消息，一行一条，不留空行。'
          : Array.from(joined.join(' ')).length > 2000
            ? '模拟消息合计最多 2000 字。'
            : ''
  const timeIssue = !optionalInt(elapsed, 86400)
    ? '距同类回复的时间必须是 0 至 86400 的整数秒。'
    : !optionalInt(volume, 1000)
      ? '近一分钟消息数必须是 0 至 1000 的整数。'
      : ''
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
    !!multiIssue ||
    !!timeIssue ||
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
      <div className="ad-sim-input">
        <div className="au-head">
          <h3 id="au-scenarios" tabIndex={-1}>
            <Play size={16} />
            接话模拟
          </h3>
          <small>不会发到微信</small>
        </div>
        <p>试用当前编辑的群策略。示例只填入内容，点击「模拟判定」后才开始判断。</p>
        <div className="as-scenarios" role="group" aria-label="填入模拟场景">
          {scenes.map((name) => (
            <button
              type="button"
              key={name}
              aria-pressed={scene === name}
              disabled={
                busy ||
                ((name === '明确 @ 我' || name === '先 @ 后提问') && !rule.self_name) ||
                ((name === '分条追问' || name === '先 @ 后提问' || name === '补充任务条件') && !canMerge)
              }
              onClick={() => choose(name)}
            >
              {name}
            </button>
          ))}
        </div>
        {!rule.self_name && <small>填写本群昵称后可模拟明确 @ 本人。</small>}
        {!canMerge && <small>开启「连发合并」后可模拟多条消息。</small>}
        {(scene === '含蓄追问' || scene === '补充任务条件') &&
          (!rule.policy?.followup_seconds || rule.policy.session_enabled === false) && (
            <small>当前未启用会话衔接。开启连续对话和「记住同一人的对话」后可对比效果。</small>
          )}
        {scene === '含蓄追问' && (
          <small>
            要让模型判断含蓄追问，需启用本群语义判断、含蓄追问开关，并在下方勾选允许本次调用模型。
          </small>
        )}
        {original && (
          <div className="as-restore">
            <span role="status">已填入「{scene}」</span>
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setSample(original)
                setOriginal(undefined)
                setScene(undefined)
              }}
            >
              恢复原输入
            </button>
          </div>
        )}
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
            placeholder={multi ? '一行一条，按收到的先后顺序填写' : '例如，今天谁负责交接？'}
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
        </label>
        <label className="au-check">
          <input
            type="checkbox"
            checked={multi}
            disabled={!canMerge && !multi}
            onChange={(e) => setMulti(e.target.checked)}
          />
          按行模拟连发
        </label>
        {multi && (
          <small>按顺序填写，最多 {maxParts} 条。假定同一人在合并窗口内发来，合计最多 2000 字。</small>
        )}
        <details className="ad-options" open={!!elapsed || !!volume}>
          <summary>模拟回复间隔与群活跃度</summary>
          <div className="as-test-timing">
            <label>
              距同类回复（秒）
              <input
                type="number"
                className="input"
                min={0}
                max={86400}
                value={elapsed}
                placeholder="不核对间隔"
                onChange={(e) => setElapsed(e.target.value)}
              />
            </label>
            <label>
              近一分钟消息数
              <input
                type="number"
                className="input"
                min={0}
                max={1000}
                value={volume}
                placeholder="含本轮，选填"
                onChange={(e) => setVolume(e.target.value)}
              />
            </label>
          </div>
          <small>主动接话和被动回复各自计时，留空可跳过间隔检查。</small>
        </details>
        {example ? (
          <ExampleHistory key={scene} example={example} />
        ) : (
          <>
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
          </>
        )}
        {custom && (
          <details className="ad-options" key={scene || 'manual'} open={!scene}>
            <summary>上轮问答{age && ' · ' + age + ' 秒前'}</summary>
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
          </details>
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
        {preview && (
          <small>按本群人格、选用的对话和可用记忆生成示例。模拟不操作微信，也不消耗接话额度。</small>
        )}
        {multiIssue || timeIssue ? (
          <p className="au-warning" role="alert">
            {multiIssue || timeIssue}
          </p>
        ) : (
          input.text &&
          invalid &&
          input.chat && <small>请检查对话内容和时间。发言人最多 128 字，模拟消息最多 2000 字。</small>
        )}
        <button type="button" className="btn primary" disabled={busy || blocked || invalid} onClick={run}>
          {busy ? '判定中…' : '模拟判定'}
        </button>
      </div>
      <div className="ad-sim-result" aria-live="polite">
        {result?.key === key ? (
          result.error ? (
            <p className="au-warning" role="alert">
              {result.error}
            </p>
          ) : (
            <LastDecision decision={result.decision} chat={rule.chat} simulation />
          )
        ) : (
          <div className="ad-sim-hint">
            <Play size={21} />
            <strong>{busy ? '正在判断…' : '模拟结果'}</strong>
            <span>
              {busy ? '模型响应可能需要一点时间。' : '填写示例或消息，点击「模拟判定」查看接话依据。'}
            </span>
          </div>
        )}
      </div>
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

type DeskView = 'overview' | 'settings' | 'simulate' | 'records'
const deskPages = [
  ['overview', '概览', Activity],
  ['settings', '群设置', SlidersHorizontal],
  ['simulate', '接话模拟', Play],
  ['records', '记录与草稿', HistoryIcon],
] as const

function deskTarget() {
  const hash = window.location.hash
  if (hash !== '#automation' && !hash.startsWith('#automation?')) return null
  const query = new URLSearchParams(hash.slice('#automation'.length))
  const view = deskPages.find(([id]) => id === query.get('view'))?.[0] ?? 'overview'
  const seq = Number(query.get('decision'))
  const decision = view === 'overview' && Number.isSafeInteger(seq) && seq > 0 ? String(seq) : undefined
  return { chat: query.get('chat') || '', view, decision }
}

function syncDeskTarget(chat: string, view: DeskView) {
  // Keep an existing link useful on reload without adding group names to the
  // address of someone who simply opened the unfiltered automation page.
  if (!window.location.hash.startsWith('#automation?')) return
  const query = new URLSearchParams()
  if (chat && deskTarget()?.chat) query.set('chat', chat)
  if (view !== 'overview') query.set('view', view)
  const hash = query.size ? '#automation?' + query.toString() : '#automation'
  window.history.replaceState(window.history.state, '', hash)
}

export function Automation({ live, overview, onChange, notify }: Props) {
  const [index, setIndex] = useState<RuleList>()
  const [indexError, setIndexError] = useState('')
  const [selected, setSelected] = useState('')
  const [view, setView] = useState<DeskView>('overview')
  const [traceTarget, setTraceTarget] = useState<{ chat: string; decision: string }>()
  const [requested, setRequested] = useState(() =>
    window.location.hash.startsWith('#automation?') ? deskTarget() : null,
  )
  const roster = useRef<HTMLDetailsElement>(null)
  useEffect(() => {
    const dismiss = (event: PointerEvent) => {
      const list = roster.current
      if (list?.open && !list.contains(event.target as Node)) list.open = false
    }
    document.addEventListener('pointerdown', dismiss)
    return () => document.removeEventListener('pointerdown', dismiss)
  }, [])
  const workspace = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const onHash = () => setRequested(deskTarget())
    window.addEventListener('hashchange', onHash)
    return () => window.removeEventListener('hashchange', onHash)
  }, [])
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
  // A normal desktop poll updates checked even when there is no new turn.
  // A pending delivery can change in place without changing the decision time.
  const latest = monitor?.last_decision
  const update =
    latest?.chat === edit.chat && latest?.time
      ? [latest.time, latest.delivery, latest.decision].join('|')
      : monitor?.checked
  const feed = useDecisions(persona && known && !isNew ? edit.chat : '', update)
  const newest = feed.items?.[0]
  const recorded =
    newest && [newest.time, newest.delivery, newest.decision].join('|') === feed.queue?.version
      ? newest
      : monitor?.last_decision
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
    if (!force && dirty && !window.confirm('切换群聊会放弃当前未保存的修改，继续吗？')) {
      syncDeskTarget(saved.chat, view)
      return false
    }
    if (!requested) {
      setTraceTarget(undefined)
      syncDeskTarget(rule.chat, rule.strategy === 'simple' && view !== 'records' ? 'overview' : view)
    }
    if (roster.current) roster.current.open = false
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
    return true
  }

  // A link selects an existing rule only. It cannot add a group, move the
  // WeChat desktop, change a mode, or bypass the unsaved-edit prompt.
  useEffect(() => {
    if (!requested || !index || pending || indexError) return
    setRequested(null)
    if (roster.current) roster.current.open = false
    const match = requested.chat ? index.rules.find((r) => r.chat === requested.chat) : undefined
    if (requested.chat && !match) {
      notify('没有找到这个群的已保存规则，请从群列表中选择。', true)
      syncDeskTarget(saved.chat, view)
      return
    }
    if (match && match.chat !== edit.chat && !selectRule(match)) return
    setTraceTarget(match && requested.decision ? { chat: match.chat, decision: requested.decision } : undefined)
    const rule = match && match.chat !== edit.chat ? match : !dirty ? remote : edit
    if (requested.view === 'simulate' && rule.strategy !== 'persona') {
      notify('接话模拟需要先选择「人格与评分」。')
      setView('overview')
      syncDeskTarget(rule.chat, 'overview')
    } else setView(requested.view)
  }, [requested, index, pending, indexError])

  function moveTo(next: DeskView, id?: string) {
    setView(next)
    syncDeskTarget(edit.chat, next)
    if (!id) {
      // A sticky toolbar may be several screens below the start of a long
      // editor. Show the first controls of the newly selected pane.
      const header = workspace.current?.querySelector('.au-desk')
      if (header && header.getBoundingClientRect().bottom < 68) {
        window.requestAnimationFrame(() =>
          workspace.current?.querySelector('.ad-tools')?.scrollIntoView({ block: 'start' }),
        )
      }
      return
    }
    window.requestAnimationFrame(() => {
      const node = workspace.current?.querySelector<HTMLElement>('#' + id)
      if (!node) return
      const details = node.closest('details')
      if (details) details.open = true
      const target = node instanceof HTMLDetailsElement ? node.querySelector('summary') : node
      target?.focus({ preventScroll: true })
      target?.scrollIntoView({ block: 'start' })
    })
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
  const status = running ? (same(saved, remote) && monitor?.status) || '等待核对监听状态' : '接话已关闭'
  const page = persona || view === 'records' ? view : 'overview'
  const attention =
    error ||
    (blocking && !indexError && (dirty || conflict) && blocking) ||
    (persona && edit.chat && (policyError || (policy && policyBlock(policy)))) ||
    ''
  const menu = deskPages.filter(([id]) => persona || id === 'overview' || id === 'records')
  const links = [
    {
      name: '@ 本人',
      detail: saved.self_name ? '@' + saved.self_name : '设置群昵称',
      icon: AtSign,
      target: 'au-self-name',
    },
    {
      name: '接话条件',
      detail: !policy
        ? '查看设置'
        : acceptsOrdinary(policy)
          ? (policy.mode_label || policy.mode) + ' · ' + policy.threshold + ' 分'
          : '仅被提及时',
      icon: Bot,
      target: 'au-criteria',
    },
    {
      name: '连续对话',
      detail: policy?.followup_seconds
        ? policy.followup_seconds + ' 秒'
        : policy
          ? '连续对话已关'
          : '查看设置',
      icon: MessagesSquare,
      target: 'au-followup',
    },
    {
      name: '回复频率',
      detail: policy
        ? '主动 ' + (policy.hourly_limit ? policy.hourly_limit + ' 次/小时' : '每小时不限')
        : '查看设置',
      icon: Clock3,
      target: 'au-frequency',
    },
  ]

  return (
    <div className="au-root" ref={workspace}>
      <section className="panel au-card au-list au-desk" aria-label="群接话列表">
        <div className="ad-pick">
          <div className="ad-group">
            <UsersRound size={18} aria-hidden="true" />
            {rules.length ? (
              <select
                className="input"
                aria-label="选择受管群"
                disabled={!!pending}
                value={edit.chat}
                onChange={(e) => {
                  const next = rules.find((r) => r.chat === e.currentTarget.value)
                  if (next && next.chat !== edit.chat) selectRule(next)
                }}
              >
                {isNew && <option value={edit.chat}>新群 · {edit.chat}</option>}
                {rules.map((rule) => (
                  <option value={rule.chat} key={rule.chat}>
                    {rule.chat}
                  </option>
                ))}
              </select>
            ) : (
              <strong>{edit.chat || '选择要接话的群'}</strong>
            )}
          </div>
          <details
            ref={roster}
            className="ad-list"
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                e.currentTarget.open = false
                e.currentTarget.querySelector('summary')?.focus()
              }
            }}
            onBlur={(e) => {
              if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) e.currentTarget.open = false
            }}
          >
            <summary aria-label="查看全部群状态">
              <span>
                {activeCount} / {rules.length} 已启用
              </span>
            </summary>
            <div className="ad-list-pop">
              <strong>分群监听状态</strong>
              <p>
                只监听已启用的群。切到其他聊天后，工作台仍会检查会话列表，发现新消息后切群核对。草稿、搜索或弹窗可能暂停操作。
              </p>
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
                      else if (roster.current) roster.current.open = false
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
            </div>
          </details>
          <div className="ad-target">
            {targetReady ? (
              <span className="ad-ok">
                <Check size={14} />
                微信已核对
              </span>
            ) : (
              <>
                <small>
                  {running && !dirty && groupError && live?.logged_in && !live.group
                    ? '添加新群时请在微信打开该群'
                    : groupError || '当前微信 · ' + live?.active}
                </small>
                <button
                  className="btn"
                  type="button"
                  disabled={!!pending || !known || !!groupError || !live}
                  onClick={useCurrent}
                >
                  使用当前群
                </button>
              </>
            )}
          </div>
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
        {indexError && (
          <p role="alert" className="au-warning">
            {indexError}
            <button type="button" onClick={onChange}>
              刷新
            </button>
          </p>
        )}

        <section className="au-status" aria-label="接话状态">
          <div className={'au-pulse' + (running ? ' is-live' : '')}>
            <Activity size={21} />
          </div>
          <div className="au-state" role="status">
            <strong>{known ? status : '正在核对接话状态'}</strong>
            <span>
              {running && (
                <>
                  {saved.mode === 'auto' ? '自动发送' : '仅生成草稿'} · {saved.chat} ·{' '}
                  {saved.strategy === 'persona'
                    ? '人格与评分'
                    : saved.trigger === ''
                      ? '无需触发词'
                      : '触发词'}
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

        <fieldset className="ad-controls" disabled={!!pending || !known}>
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
          <div className="au-strategies" role="group" aria-label="选择接话策略">
            <button
              type="button"
              aria-pressed={persona}
              onClick={() => {
                if (!persona) {
                  patch({ strategy: 'persona' })
                  moveTo('settings')
                }
              }}
            >
              <Bot size={17} />
              人格与评分
            </button>
            <button
              type="button"
              aria-pressed={!persona}
              onClick={() => {
                if (persona) {
                  patch({ strategy: 'simple' })
                  moveTo('overview')
                }
              }}
            >
              <SlidersHorizontal size={16} />
              简单规则
            </button>
          </div>
        </fieldset>
        {(!edit.chat || edit.mode !== saved.mode) && (
          <p className={'au-mode-hint' + (edit.mode === 'auto' ? ' au-caution' : '')}>
            {!edit.chat ? '在微信打开目标群，选择「使用当前群」，再选择接话模式。' : mode.hint}
          </p>
        )}
      </section>
      <div className="ad-tools" data-dirty={dirty} data-compact={!dirty && page !== 'settings'}>
        <div className="ad-tabs" role="group" aria-label="接话工作区">
          {menu.map(([id, title, Icon]) => (
            <button
              type="button"
              key={id}
              aria-pressed={page === id}
              disabled={!!requested && !indexError}
              aria-controls={'au-view-' + id}
              onClick={() => moveTo(id)}
            >
              <Icon size={16} aria-hidden="true" />
              {!persona && id === 'overview' ? '触发设置' : title}
            </button>
          ))}
        </div>
        <div className="au-actions">
          {known && saved.chat && !dirty && page === 'settings'
            ? <button className="btn" type="button" onClick={() => {location.hash = 'diagnostics?tab=habits&chat=' + encodeURIComponent(saved.chat)}}><Activity size={15}/>接话习惯与功能诊断</button>
            : <span>{!known ? '等待同步' : dirty ? '有未保存的修改' : '已与当前设置同步'}</span>}
          <button className="btn" type="button" disabled={!!pending || (!dirty && !conflict)} onClick={reset}>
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

        {attention && (
          <p className="au-warning" role="alert">
            <CircleAlert size={15} />
            {attention}
            {policyError && (
              <button type="button" onClick={onChange}>
                重试
              </button>
            )}
            {persona && fieldsError && page !== 'settings' && (
              <button type="button" onClick={() => moveTo('settings')}>
                检查设置
              </button>
            )}
          </p>
        )}
      </div>
      {persona ? (
        <>
          <div id="au-view-overview" hidden={page !== 'overview'}>
            <div className="panel ad-links" role="group" aria-label="本群已保存设置">
              {links.map(({ name, detail, icon: Icon, target }) => (
                <button type="button" key={name} onClick={() => moveTo('settings', target)}>
                  <Icon size={17} aria-hidden="true" />
                  <span>
                    {name}
                    <b>{detail}</b>
                  </span>
                  <ChevronRight size={15} aria-hidden="true" />
                </button>
              ))}
            </div>
            <SessionPanel
              key={JSON.stringify([edit.chat, traceTarget?.decision])}
              decision={traceTarget?.chat === edit.chat ? traceTarget.decision : undefined}
              feed={feed}
              describe={(d) => reasons[d.reason] || d.reason || '未记录判定原因'}
              jump={(id) => moveTo(id === 'au-scenarios' ? 'simulate' : 'settings', id)}
            />
            {(!feed.chat || isNew) && (
              <section className="panel au-card ad-start">
                <h3>{edit.chat ? '先试一条，再开启接话' : '先在微信中打开目标群'}</h3>
                <p>
                  {edit.chat
                    ? '在群设置里填写自己的群昵称，试用模拟判定。开启草稿模式后，可在记录里核对措辞。'
                    : '请确认群名唯一、输入框为空，再选择「使用当前群」。'}
                </p>
                {edit.chat && (
                  <button className="btn" type="button" onClick={() => moveTo('settings', 'au-self-name')}>
                    设置本群昵称
                  </button>
                )}
              </section>
            )}
          </div>
          <div id="au-view-settings" className="au-grid" hidden={page !== 'settings'}>
            <section className="panel au-card au-editor">
              <div className="au-head">
                <h3>{isNew ? '新群规则' : '接话规则'}</h3>{' '}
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
                {' '}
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
                  source={indexError ? undefined : monitor?.source}
                  onChange={(policy) => patch({ policy })}
                />
              </fieldset>
            </section>
            <div className="au-side">
              <details className="panel au-card ad-details">
                <summary>查看生效策略</summary>
                <PolicyDetails
                  policy={policy}
                  chat={edit.chat}
                  error={policyError}
                  refresh={onChange}
                  customized={!!saved.policy?.mode || saved.policy?.threshold != null}
                />
              </details>
              <LastDecision decision={recorded} chat={edit.chat} />
            </div>
          </div>
          <div id="au-view-simulate" hidden={page !== 'simulate'}>
            <Simulator
              key={edit.chat}
              rule={candidate}
              blocked={!!fieldsError || !!pending || !known || !!indexError}
            />
          </div>
        </>
      ) : (
        <section id="au-view-overview" className="panel au-card au-editor" hidden={page !== 'overview'}>
          <div className="au-head">
            <h3>{isNew ? '新群规则' : '接话规则'}</h3>{' '}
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
            {' '}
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
          </fieldset>
        </section>
      )}
      {page === 'records' && edit.chat && !isNew && (
        <div className="au-head" style={{ marginBottom: 10 }}>
          <a href={'#traces?chat=' + encodeURIComponent(edit.chat)}>
            本群消息处理追踪 <ArrowUpRight size={14}/>
          </a>
        </div>
      )}
      <div id="au-view-records" hidden={page !== 'records'} className={persona ? 'au-grid' : ''}>
        {persona && <History key={edit.chat} feed={feed} />}
        {page === 'records' && (
          <Drafts key={edit.chat} chat={edit.chat} checked={monitor?.checked ?? ''} notify={notify} />
        )}
      </div>
      <details className="panel au-card au-guide ad-details" hidden={page !== 'overview'}>
        <summary>
          <ShieldCheck size={16} aria-hidden="true" />
          接话条件与当前模型
        </summary>
        <p>
          <Bot size={15} />
          <span>当前模型</span>
          <strong>{activeModel?.name || activeModel?.model || '未配置'}</strong>
        </p>
        <ul>
          <li>启用时请在微信中打开目标群，确保群名唯一、输入框为空。保存后无需一直停留在该群。</li>
          <li>有新消息时优先处理接话，空闲时再复查群成员。群组目录中新发现的群不会自动开启接话。</li>
          <li>
            只处理能核对发言者的单行文字。
            {persona
              ? '本群开启合并时，可把同一成员连续发来的消息一起判断。'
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
      </details>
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
