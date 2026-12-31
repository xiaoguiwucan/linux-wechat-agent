import { useEffect, useRef, useState } from 'react'
import {
  Activity,
  BellRing,
  MessageCircleMore,
  Bot,
  BrainCircuit,
  Camera,
  CircleCheck,
  Gauge,
  Images,
  ListChecks,
  MessagesSquare,
  Quote,
  ShieldCheck,
  RefreshCw,
  Save,
  ScanEye,
  Settings2,
  Sparkles,
  Workflow,
} from 'lucide-react'
import { api, type Notify } from './api'
import { BUILTIN_LABELS } from './SkillStudio'
import { healthLabel, type Readiness } from './SkillHealth'
import './diagnostics.css'
import { Recovery, useRecovery, phaseName } from './Recovery'
import { TopicInsights } from './TopicInsights'

type Field = boolean | string | number
type Options = Record<string, Field>
type Rule = { chat: string; mode: string; policy?: Options }
type Skill = { skill_id: string; name: string; readiness?: Readiness }
type State = {
  chat: string
  version: string
  expected: Options
  settings: Options
  mode: string
  monitor: {
    status: string
    checked: string
    source?: string
    async?: {
      phase: string
      queued: number
      oldest_seconds: number
      completed: number
      failed: number
      expired: number
      rejected: number
      last_error: string
      priority_queued: number
      saturated: boolean
      last_ms: number
    }
  }
  vision: { model: string; error?: string; automatic: boolean }
  reply: {
    paused: boolean
    sender: boolean
    agent: boolean
    allowed: boolean
    automatic: boolean
    group: boolean
  }
  photos: {
    status: string
    captured: number
    pending: number
    analyzed: number
    failed: number
    last_error?: string
  }
  recall?: {
    seq: number
    at: string
    evidence: {
      count: number
      status: string
      reason: string
      elapsed_ms: number
      retry_count?: number
      error_code?: string
      error_stage?: string
      warning?: string
      items?: { kind: string; score_pct: number; age_days: number; source_id: string }[]
    }
  }
}
type Test = { matched: boolean; description: string; elapsed_ms: number; model: string }
const runtimeDefaults: Options = {
  window_monitor: true,
  trace_enabled: true,
  image_casual: true,
  image_max_edge: 640,
  image_capture_retries: 3,
  image_followup_seconds: 600,
  image_merge_ms: 3500,
  image_question_wait_ms: 12000,
  image_late_seconds: 30,
  direct_retry_limit: 2,
  direct_retry_seconds: 45,
  quote_direct: false,
  quote_image: true,
  room_isolation: true,
  room_recovery_seconds: 15,
  recovery_pages: 3,
  feed_dedup_seconds: 30,
  natural_chat: true,
  topic_mode: 'off',
  topic_gap_minutes: 10,
  topic_hourly_limit: 5,
  topic_repeat_minutes: 30,
  topic_window_seconds: 300,
  topic_confidence_pct: 75,
  topic_dynamic_enabled: true,
  topic_activity_pct: 65,
  topic_floor_pct: 60,
  topic_ceiling_pct: 90,
  topic_interest_weight: 10,
  topic_learn_enabled: true,
  topic_profile_days: 7,
  topic_learn_min: 2,
  topic_preview_enabled: true,
  topic_pair_enabled: true,
  topic_text_enabled: true,
  topic_image_enabled: true,
  topic_article_enabled: true,
  topic_folded_enabled: true,
  topic_interest: '',
  interest_bonus: 12,
  quiet_bonus: 8,
  quiet_minutes: 30,
  answered_penalty: 20,
  continuity_guard: true,
  continuity_seconds: 120,
  semantic_followup: true,
  casual_brevity: true,
  recall_retries: 2,
  recall_retry_ms: 80,
  image_context_limit: 3,
  vision_fast: true,
  vision_fast_tokens: 64,
  vision_priority: true,
  vision_wait_seconds: 45,
  vision_slow_seconds: 10,
  missed_alerts: true,
  reply_alert_seconds: 45,
}
const preciseFields = {
  continuity_seconds: ['连续对话保护时间', 10, 300, '秒', 'continuity', '从上次确认送达起，优先判断同一人的追问。'],
  reply_alert_seconds: ['回复超时提醒', 5, 180, '秒', 'continuity', '明确 @ 后迟迟没有确认送达时，提示核对。'],
  vision_slow_seconds: ['慢识别提醒', 2, 60, '秒', 'continuity', '图片分析达到这一时长，提示检查模型耗时。'],
  vision_wait_seconds: ['看图回复等待上限', 5, 90, '秒', 'vision', '主动跟图也使用本群上限，最多等 22 秒，并为语义判断和发送留出时间。'],
  vision_fast_tokens: ['快速识别输出上限', 32, 160, '令牌', 'vision', '较短的描述可减少推理用时。'],
  recall_retries: ['记忆读取重试次数', 0, 3, '次', 'recall', '只对暂时性失败重试。0 表示关闭重试。'],
  recall_retry_ms: ['记忆重试间隔', 20, 300, '毫秒', 'recall', '读取遇阻后，稍等再试。'],
  image_context_limit: ['近期图片数量', 1, 8, '张', 'recall', '追问时，在本群同一成员的近几张图中查找。'],
  image_max_edge: ['分析图最长边', 384, 2048, '像素', 'vision', '缩放分析用的副本，保留原图。'],
  image_capture_retries: ['原图重试次数', 0, 5, '次', 'vision', '设为 0 时只尝试一次。'],
  image_merge_ms: ['图文合并等待', 500, 10000, '毫秒', 'vision', '先发图时，等同一人补充文字。'],
  image_followup_seconds: ['看图追问时长', 30, 3600, '秒', 'vision', '看图后，同一人还能接着问多久。'],
  image_question_wait_ms: [
    '提问后等图',
    1000,
    30000,
    '毫秒',
    'vision',
    '先 @ 本人并明确要求看图时，等同一人发图。',
  ],
  image_late_seconds: ['迟到图片配对时限', 5, 120, '秒', 'vision', '先文后图时等待补图。先图后文时，明确看图的问题也可在此时限内匹配同一人紧邻的单张图片。'],
  direct_retry_limit: ['@ 本人重试上限', 0, 3, '次', 'habits', '0 表示关闭重试。'],
  direct_retry_seconds: ['重试有效期', 5, 180, '秒', 'habits', '所有重试共用这段时间。'],
  room_recovery_seconds: ['群窗口重试间隔', 5, 120, '秒', 'queue', '窗口缺失或异常后，间隔多久再试。'],
  feed_dedup_seconds: ['跨来源去重时长', 3, 90, '秒', 'queue', '对照不同来源，避免同一消息被重复处理。'],
  recovery_pages: ['历史核验页数', 1, 8, '页', 'recovery', '含当前页。设为 1 时不翻页，遇到冲突会停止。'],
  interest_bonus: ['兴趣加分', 0, 30, '分', 'habits', '话题符合偏好时更愿意接话。'],
  answered_penalty: ['已获答复减分', 0, 40, '分', 'habits', '已有群友回答时减少插话。'],
  quiet_minutes: ['安静时长', 5, 240, '分钟', 'habits', '从助手上次在本群发言算起。'],
  quiet_bonus: ['安静加分', 0, 20, '分', 'habits', '达到安静时长后提高参与意愿。'],
  topic_gap_minutes: ['跟话题间隔', 5, 60, '分钟', 'habits', '两次跟话题至少间隔多久。'],
  topic_hourly_limit: ['每小时上限', 1, 5, '次', 'habits', '本群最近一小时最多跟话题几次。'],
  topic_repeat_minutes: ['同话题间隔', 10, 120, '分钟', 'habits', '再次参与同一话题前至少等待多久。'],
  topic_window_seconds: ['话题回看时长', 60, 900, '秒', 'habits', '只参考本群这段时间内的公开发言。'],
  topic_confidence_pct: ['最低置信度', 50, 95, '%', 'habits', '动态模式以此为基础调整接话门槛。'],
  topic_activity_pct: ['接话积极度', 0, 100, '%', 'habits', '越高越愿意参与公开讨论。'],
  topic_floor_pct: ['门槛下限', 50, 95, '%', 'habits', '门槛最低可降至此值。'],
  topic_ceiling_pct: ['门槛上限', 50, 95, '%', 'habits', '门槛最高可升至此值。'],
  topic_interest_weight: ['兴趣权重', 0, 25, '点', 'habits', '兴趣匹配对动态门槛的影响。'],
  topic_profile_days: ['学习天数', 1, 30, '天', 'habits', '使用本群近期的公开讨论。'],
  topic_learn_min: ['最少提及', 2, 10, '次', 'habits', '独立提及次数不足时不纳入画像。'],
} as const
type PreciseField = keyof typeof preciseFields
const topicModes = [
  ['off', '关闭'],
  ['observe', '仅观察'],
  ['auto', '低频接话'],
] as const
const topicLimits = ['topic_gap_minutes', 'topic_hourly_limit', 'topic_repeat_minutes'] as const
const topicCriteria = ['topic_window_seconds', 'topic_confidence_pct'] as const
const topicSources = [
  ['topic_text_enabled', '文字'],
  ['topic_image_enabled', '图片'],
  ['topic_article_enabled', '文章'],
  ['topic_folded_enabled', '折叠消息'],
] as const
const dynamicFields = ['topic_activity_pct', 'topic_interest_weight', 'topic_floor_pct', 'topic_ceiling_pct'] as const
const learningFields = ['topic_profile_days', 'topic_learn_min'] as const
const topicNumbers = new Set<string>([...topicLimits, ...topicCriteria, ...dynamicFields, ...learningFields])
const topicOptions = new Set([
  ...topicNumbers, 'topic_pair_enabled', ...topicSources.map(([key]) => key),
  'topic_dynamic_enabled', 'topic_learn_enabled', 'topic_preview_enabled',
])

// An old diagnostics response may still contain the previous cap. Preserve
// its expected snapshot so the next edit can use the normal stale-write check.
function normalizeTopicCap(state: State): State {
  return state.settings.topic_hourly_limit === 6
    ? { ...state, settings: { ...state.settings, topic_hourly_limit: 5 } }
    : state
}
const tabs = [
  ['overview', '诊断总览', Activity],
  ['continuity', '连续对话', MessageCircleMore],
  ['habits', '接话习惯', MessagesSquare],
  ['vision', '原图与视觉', ScanEye],
  ['recall', '长期记忆', BrainCircuit],
  ['queue', '多群调度', Workflow],
  ['recovery', '在线与补收', Activity],
] as const
const phase: Record<string, string> = {
  idle: '空闲',
  queued: '排队中',
  planning: '生成中',
  awaiting_image: '等候补图',
  delay: '等待投递',
  sending: '发送中',
}
const sources: Record<string, string> = {
  dialogue: '历史对话',
  fact: '事实',
  person: '成员画像',
  event: '事件',
  group: '群摘要',
  image: '图片描述',
  public_fact: '群公共事实',
  public_event: '群公共事件',
  public_person: '同群成员画像',
  public_dialogue: '同群记录',
}
const recallErrors: Record<string, string> = {
  busy: '索引繁忙',
  missing: '索引未就绪',
  schema: '索引结构异常',
  data: '索引内容异常',
  corrupt: '索引损坏',
  timeout: '读取超时',
  worker: '读取任务中断',
  capacity: '并发已满',
  unreadable: '暂时无法读取',
}
const recallOptions: [string, string][] = [
  ['recall_dialogue', '历史对话'],
  ['recall_facts', '事实'],
  ['recall_people', '成员画像'],
  ['recall_events', '事件'],
  ['recall_group', '群摘要'],
  ['recall_images', '图片描述'],
  ['recall_public_history', '本群公共记录'],
]
const fmt = (n: number) => (n / 1000).toFixed(1) + ' 秒'
const msg = (e: unknown) => (e instanceof Error ? e.message : '读取失败，请重试')
function Indicator({
  title,
  state,
  desc,
  icon: Icon,
  onClick,
  tone = 'plain',
}: {
  title: string
  state: string
  desc: string
  icon: typeof Workflow
  onClick: () => void
  tone?: string
}) {
  return (
    <button type="button" className="dx-row" onClick={onClick}>
      <Icon size={19} />
      <span>
        <strong>{title}</strong>
        <small>{desc}</small>
      </span>
      <b data-tone={tone}>{state}</b>
    </button>
  )
}
export function Diagnostics({ notify }: { notify: Notify }) {
  const target = new URLSearchParams(location.hash.split('?')[1])
  const [tab, setTab] = useState<string>(tabs.find((t) => t[0] === target.get('tab'))?.[0] || 'overview')
  const [visionSection, setVisionSection] = useState<'pair' | 'speed' | 'model'>(
    target.get('section') === 'speed' ? 'speed' : target.get('section') === 'model' ? 'model' : 'pair',
  )
  const [rules, setRules] = useState<Rule[]>()
  const [chat, setChat] = useState(target.get('chat') || '')
  const [data, setData] = useState<State>()
  const [draft, setDraft] = useState<Options>({})
  const [skills, setSkills] = useState<Skill[]>()
  const [err, setErr] = useState('')
  const [skillErr, setSkillErr] = useState('')
  const [busy, setBusy] = useState('')
  const [test, setTest] = useState<Test>()
  const [stamp, setStamp] = useState('')
  const [tick, tickNow] = useState(0)
  const gen = useRef(0)
  useEffect(() => {
    let valid = true
    api<{ rules: Rule[] }>('/v1/rules')
      .then((v) => {
        if (!valid) return
        const list = v.rules.filter((r) => r.chat)
        setRules(list)
        setChat((c) => c || list.find((r) => r.mode === 'auto')?.chat || list[0]?.chat || '')
      })
      .catch((e) => {
        if (valid) setErr(msg(e))
      })
    api<{ skills: Skill[] }>('/api/skills')
      .then((v) => {
        if (valid) {
          setSkills(v.skills)
          setSkillErr('')
        }
      })
      .catch((e) => {
        if (valid) setSkillErr(msg(e))
      })
    return () => {
      valid = false
    }
  }, [tick])
  useEffect(() => {
    const id = ++gen.current
    setErr('')
    setData(undefined)
    setDraft({})
    setTest(undefined)
    if (!chat) return
    api<State>('/v1/diagnostics?chat=' + encodeURIComponent(chat))
      .then(normalizeTopicCap)
      .then((v) => {
        if (gen.current !== id || v.chat !== chat) return
        setData(v)
        setDraft(v.settings)
        setStamp(new Date().toLocaleTimeString('zh-CN', { hour12: false }))
      })
      .catch((e) => {
        if (gen.current === id) setErr(msg(e))
      })
    return () => {
      gen.current++
    }
  }, [chat, tick])
  const value = (key: string) => draft[key] ?? runtimeDefaults[key]
  const rule = rules?.find((r) => r.chat === chat)?.policy
  const topicMode = topicModes.find(([mode]) => mode === value('topic_mode')) ?? topicModes[0]
  const followingTopics = topicMode[0] !== 'off'
  const missingTopicRequirements = [
    !value('natural_chat') && '自然参与群聊',
    rule?.atmosphere_enabled === false && '氛围判断',
    rule?.semantic !== true && '语义判断',
    rule?.quote_mode === 'off' && '微信原生引用',
    !topicSources.some(([key]) => value(key)) && '至少一种消息类型',
  ].filter(Boolean)
  const topicReady = !missingTopicRequirements.length
  const hourlyLimit = Number(rule?.hourly_limit)
  const lowerLimit = hourlyLimit > 0 && hourlyLimit < Number(value('topic_hourly_limit'))
  // Disabled topic settings retain the saved limits. Hidden edits must
  // neither block saving a different field nor silently change this group.
  const dynamic = !!value('topic_dynamic_enabled')
  const learning = !!value('topic_learn_enabled')
  const hiddenLimit = (key: string) =>
    (!followingTopics && topicOptions.has(key)) ||
    (!dynamic && dynamicFields.some((k) => k === key)) ||
    (!learning && learningFields.some((k) => k === key))
  const diff = Object.fromEntries(
    Object.entries(draft).filter(([k, v]) => !hiddenLimit(k) && (data?.settings[k] ?? runtimeDefaults[k]) !== v),
  )
  const seconds = Math.min(
    Number(value('continuity_seconds')),
    Number(rule?.session_seconds ?? Infinity),
    Number(rule?.followup_seconds ?? Infinity),
  )
  const topics = String(value('topic_interest'))
  const topicLength = Array.from(topics).length
  const invalidTopic = topicLength > 160 || topics.includes('\0')
  const invalidNumber = Object.entries(preciseFields).find(([key, [, min, max]]) => {
    if (hiddenLimit(key)) return false
    const n = value(key)
    return typeof n !== 'number' || !Number.isInteger(n) || n < min || n > max
  })
  const invalid = invalidNumber
    ? {
        field: invalidNumber[0],
        tab: invalidNumber[1][4],
        error:
          invalidNumber[1][0] + '请设为 ' + invalidNumber[1][1] + ' 至 ' + invalidNumber[1][2] + ' 的整数。',
      }
    : invalidTopic
      ? { field: 'topic_interest', tab: 'habits', error: '偏好话题最多 160 字，不能包含空字符。' }
      : followingTopics && dynamic && Number(value('topic_floor_pct')) > Number(value('topic_ceiling_pct'))
        ? { field: 'topic_floor_pct', tab: 'habits', error: '动态门槛下限不能高于上限。' }
        : undefined
  const dirty = Object.keys(diff).length > 0
  const recovery = useRecovery(chat, tab === 'overview' || tab === 'recovery')
  const updated = useRef(false)
  updated.current = dirty || !!busy
  const [stale, mark] = useState(false)
  useEffect(() => {
    mark(false)
    if (!chat) return
    let valid = true,
      running = false
    const timer = window.setInterval(async () => {
      if (document.hidden || running || updated.current) return
      running = true
      try {
        const current = normalizeTopicCap(await api<State>('/v1/diagnostics?chat=' + encodeURIComponent(chat)))
        if (valid && current.chat === chat && !updated.current) {
          setData(current)
          setDraft(current.settings)
          setStamp(new Date().toLocaleTimeString('zh-CN', { hour12: false }))
          setErr('')
          mark(false)
        }
      } catch {
        if (valid) mark(true)
      } finally {
        running = false
      }
    }, 10000)
    return () => {
      valid = false
      window.clearInterval(timer)
    }
  }, [chat, tick])
  const leave = () => !dirty || window.confirm('离开将丢弃「' + chat + '」未保存的设置，继续吗？')
  const go = (hash: string) => {
    if (leave()) location.hash = hash
  }
  const move = (id: string) => {
    if (id === 'vision') setVisionSection('pair')
    setTab(id)
  }
  const adjustSpeed = () => {
    setTab('vision')
    setVisionSection('speed')
  }
  const run = async (action: 'save' | 'test') => {
    if (!data || busy || data.chat !== chat || invalid) return
    if (
      action === 'save' &&
      draft.image_analyze &&
      draft.image_engine === 'custom' &&
      (diff.image_analyze || diff.image_engine || diff.image_capture === true) &&
      !window.confirm(
        '启用后将把本群待处理的照片（含已上传的原图）和后续来图交给技能管理中的自定义模型，可能产生费用，确认继续？',
      )
    )
      return
    const id = gen.current
    setBusy(action)
    setErr('')
    try {
      if (action === 'save') {
        await api('/v1/group-runtime', { chat, settings: diff, expected: data.expected })
        if (gen.current === id) {
          notify('已保存「' + chat + '」的独立配置')
          tickNow((v) => v + 1)
        }
      } else {
        setTest(undefined)
        const result = await api<Test>('/v1/diagnostics', { chat })
        if (gen.current === id) setTest(result)
      }
    } catch (e) {
      if (gen.current === id) setErr(msg(e))
    } finally {
      if (gen.current === id) setBusy('')
    }
  }
  const set = (key: string, value: Field) => setDraft((v) => ({ ...v, [key]: value }))
  const toggle = (key: string, label: string, help?: string) => (
    <label className="dx-toggle" key={key}>
      <span>
        {label}
        {help && <small>{help}</small>}
      </span>
      <input
        type="checkbox"
        role="switch"
        checked={!!value(key)}
        onChange={(e) => set(key, e.target.checked)}
      />
    </label>
  )
  const number = (key: string, label: string, min: number, max: number, unit: string) => (
    <label className="dx-slider" key={key}>
      <span>
        {label}
        <b>
          {draft[key]} {unit}
        </b>
      </span>
      <input
        type="range"
        min={min}
        max={max}
        value={Number(draft[key])}
        onChange={(e) => set(key, Number(e.target.value))}
      />
    </label>
  )
  const precise = (key: PreciseField) => {
    const [label, min, max, unit, , help] = preciseFields[key]
    const raw = value(key)
    return (
      <div className="dx-precise" key={key}>
        <label htmlFor={'dx-' + key} title={help}>{label}</label>
        <div>
          <input
            id={'dx-' + key}
            type="number"
            min={min}
            max={max}
            step={1}
            aria-invalid={invalid?.field === key}
            aria-describedby={'dx-help-' + key}
            value={String(raw)}
            onChange={(e) => set(key, e.target.value === '' ? '' : e.target.valueAsNumber)}
          />
          <span>{unit}</span>
        </div>
        <input
          type="range"
          aria-label={label + '滑块'}
          aria-valuetext={raw + ' ' + unit}
          aria-describedby={'dx-help-' + key}
          min={min}
          max={max}
          value={Number(raw)}
          onChange={(e) => set(key, e.target.valueAsNumber)}
        />
        <small id={'dx-help-' + key}>
          {topicNumbers.has(key) ? (
            <>
              {min}–{max} {unit}
              <span>默认 {runtimeDefaults[key]} {unit}</span>
            </>
          ) : (
            <>
              {help}
              <span>
                {min}–{max} {unit} · 默认 {runtimeDefaults[key]}
              </span>
            </>
          )}
        </small>
      </div>
    )
  }
  const visionSections = [
    ['pair', '收图与追问'],
    ['speed', '速度与优先级'],
    ['model', '引擎与提示词'],
  ] as const
  const a = data?.monitor.async
  const m = data?.recall?.evidence
  const ph = data?.photos
  const p = data?.reply
  const blocked = recovery.alert || (p && (!p.agent || !p.allowed || p.sender || p.paused))
  const link = 'automation?view=settings&chat=' + encodeURIComponent(chat)
  const visionTest = (
    <div className="dx-test">
      <span>
        <i aria-hidden="true" />
        <i aria-hidden="true" /> 用无文字样图验证模型，不发送微信消息
      </span>
      <button
        className="btn"
        disabled={!!busy || dirty || data?.settings.image_engine === 'ocr'}
        onClick={() => run('test')}
      >
        <ScanEye size={16} />
        {busy === 'test' ? '识别中…' : '测试视觉模型'}
      </button>
      {test && (
        <p data-tone={test.matched ? 'good' : 'warn'}>
          {test.matched ? '样图匹配' : '请人工核对'} · {test.model} · {fmt(test.elapsed_ms)}　
          {test.description}
        </p>
      )}
    </div>
  )
  const evidence = m && (
    <div className="dx-evidence">
      <strong>最近一次召回 · 第 {data?.recall?.seq} 次决策</strong>
      <small>
        {m.reason} · {m.elapsed_ms} 毫秒
        {m.retry_count ? ' · 已重试 ' + m.retry_count + ' 次' : ''}
      </small>
      {(m.error_code || m.warning) && (
        <small data-tone="warn">
          {[m.error_stage, m.error_code && (recallErrors[m.error_code] || '读取异常'), m.warning].filter(Boolean).join(' · ')}
        </small>
      )}
      <div>
        {m.items?.map((x, i) => (
          <span key={i}>
            {sources[x.kind] || x.kind} · {x.score_pct}% · {x.age_days} 天前
          </span>
        ))}
      </div>
    </div>
  )
  return (
    <div className="dx">
      <section className="panel dx-top">
        <label>
          <Settings2 size={17} />
          当前群
          <select
            aria-label="诊断群组"
            value={chat}
            disabled={!!busy || !rules?.length}
            onChange={(e) => {
              if (leave()) setChat(e.target.value)
            }}
          >
            {!rules?.some((r) => r.chat === chat) && (
              <option value={chat}>{chat || (rules ? '尚无规则' : '选择群组')}</option>
            )}
            {rules?.map((r) => (
              <option value={r.chat} key={r.chat}>
                {r.chat}
              </option>
            ))}
          </select>
        </label>
        <small>
          {data
            ? 'v' +
              data.version +
              ' · ' +
              stamp +
              (stale ? ' · 刷新失败，数据可能过期' : dirty ? ' · 编辑中' : ' · 每 10 秒更新')
            : ''}
        </small>
        <button
          className="btn"
          disabled={!!busy}
          onClick={() => go('traces' + (chat ? '?chat=' + encodeURIComponent(chat) : ''))}
        >
          <Activity size={15} />
          消息处理追踪
        </button>
        <button
          className="btn"
          disabled={!!busy}
          onClick={() => {
            if (leave()) {
              setErr('')
              tickNow((v) => v + 1)
            }
          }}
        >
          <RefreshCw size={15} />
          刷新
        </button>
      </section>
      <section className="panel dx-panel">
        <div className="dx-tabs">
          {tabs.map(([key, title, Icon]) => (
            <button key={key} aria-pressed={tab === key} onClick={() => move(key)}>
              <Icon size={16} />
              {title}
            </button>
          ))}
        </div>
        {err && (
          <p className="dx-error" role="alert">
            {err}　<button onClick={() => go(link)}>查看群设置</button>
          </p>
        )}
        {!data &&
          !err &&
          (rules?.length === 0 ? (
            <div className="dx-empty">
              创建群规则后可独立设置原图、召回及调度。{' '}
              <button className="btn" onClick={() => go('automation')}>
                前往自动接话
              </button>
            </div>
          ) : (
            <div className="dx-empty" role="status">
              正在核对本群运行数据…
            </div>
          ))}
        {data && data.chat === chat && ph && p && (
          <>
            {tab === 'overview' ? (
              <div className="dx-content">
                <div className="dx-columns">
                  <div>
                    <h3>
                      <ListChecks size={18} />
                      接话链路
                    </h3>
                    <Indicator
                      title="在线与补收"
                      icon={Activity}
                      state={
                        recovery.err
                          ? '需检查'
                          : recovery.late
                            ? '检查超时'
                            : phaseName[recovery.g?.phase || ''] || '核实中'
                      }
                      desc={
                        recovery.err ||
                        recovery.r?.last_error ||
                        (recovery.alert ? recovery.g?.reason : '') ||
                        (recovery.r
                          ? (phaseName[recovery.r.phase] || '本群') +
                            ' · 已补收 ' +
                            recovery.r.recovered +
                            ' 条 · 待核对 ' +
                            recovery.r.pending +
                            ' 条'
                          : '查看连接状态、重登进度与历史记录')
                      }
                      tone={
                        recovery.alert || recovery.err || recovery.r?.last_error
                          ? 'warn'
                          : recovery.g?.phase === 'online'
                            ? 'good'
                            : ''
                      }
                      onClick={() => move('recovery')}
                    />
                    <Indicator
                      title="群监听与投递"
                      icon={Bot}
                      state={
                        blocked
                          ? '受限'
                          : data.mode === 'auto'
                            ? '自动回复'
                            : data.mode === 'off'
                              ? '已停用'
                              : '仅草稿'
                      }
                      desc={data.monitor.status || '等待首次检查'}
                      tone={blocked ? 'warn' : data.mode === 'auto' ? 'good' : ''}
                      onClick={() => go(link)}
                    />
                    <Indicator
                      title="连续对话"
                      icon={MessageCircleMore}
                      state={value('continuity_guard') ? '保护 ' + value('continuity_seconds') + ' 秒' : '保护已关'}
                      desc={value('missed_alerts') ? '同人追问、语义判断和漏回提醒' : '同人追问与语义判断 · 漏回提醒已关'}
                      onClick={() => move('continuity')}
                    />
                    <Indicator
                      title="接话习惯"
                      icon={MessagesSquare}
                      state={
                        followingTopics
                          ? topicReady ? topicMode[1] : '跟话题待开启'
                          : value('natural_chat') ? '自然参与' : '原有评分'
                      }
                      desc={
                        '偏好话题、引用方式和 @ 本人重试 · ' +
                        (value('direct_retry_limit')
                          ? '最多 ' + value('direct_retry_limit') + ' 次'
                          : '不重试')
                      }
                      onClick={() => move('habits')}
                    />
                    <Indicator
                      title="微信原图"
                      icon={Camera}
                      state={
                        data.mode === 'off' || blocked
                          ? '已暂停'
                          : !draft.image_capture
                            ? '未开启'
                            : ph.status === 'error'
                              ? '需检查'
                              : ph.status === 'working'
                                ? '处理中'
                                : ph.captured
                                  ? '已采集'
                                  : '等待来图'
                      }
                      desc={
                        ph.last_error ||
                        '已采集 ' + ph.captured + ' 张微信原图，照片库待解析 ' + ph.pending + ' 张'
                      }
                      tone={ph.last_error ? 'warn' : ph.captured && draft.image_capture ? 'good' : ''}
                      onClick={() => move('vision')}
                    />
                    <Indicator
                      title="图片理解"
                      icon={Images}
                      state={
                        data.vision.error
                          ? '需配置'
                          : data.mode === 'off' || blocked
                            ? '已暂停'
                            : !draft.image_analyze
                              ? '未开启'
                              : !data.vision.automatic
                                ? '技能未开启'
                                : '已配置'
                      }
                      desc={
                        data.vision.error ||
                        data.vision.model + ' · 照片库成功 ' + ph.analyzed + ' 张，失败 ' + ph.failed + ' 张'
                      }
                      tone={data.vision.error || ph.failed ? 'warn' : ''}
                      onClick={() => move('vision')}
                    />
                    <Indicator
                      title="长期记忆"
                      icon={BrainCircuit}
                      state={
                        !draft.recall_enabled
                          ? '已关闭'
                          : !m
                            ? '等待对话'
                            : m.status === 'unavailable'
                              ? '暂不可用'
                              : m.count
                                ? '命中 ' + m.count + ' 条'
                                : m.status === 'skipped'
                                  ? '本次跳过'
                                  : '本次未命中'
                      }
                      desc={
                        m?.reason ||
                        '近 ' + draft.recall_days + ' 天 · 每次最多 ' + draft.recall_limit + ' 条'
                      }
                      tone={
                        m?.status === 'unavailable' || m?.warning ? 'warn' : m?.count && draft.recall_enabled ? 'good' : ''
                      }
                      onClick={() => move('recall')}
                    />
                    <Indicator
                      title="异步队列"
                      icon={Workflow}
                      state={a ? phase[a.phase] || a.phase : '待初始化'}
                      desc={
                        a?.last_error ||
                        '等待 ' + (a?.queued || 0) + ' 条 · 已完成 ' + (a?.completed || 0) + ' 次'
                      }
                      tone={a?.saturated || a?.last_error ? 'warn' : ''}
                      onClick={() => move('queue')}
                    />
                  </div>
                  <div>
                    <h3>
                      <Sparkles size={18} />
                      全局技能 <button onClick={() => go('skills')}>技能管理 ↗</button>
                    </h3>
                    <small>全局记录与分群模型分开统计。下方可单独测试本群视觉模型。</small>
                    {skillErr && <p role="alert">{skillErr}</p>}
                    {skills?.map((sk) => (
                      <Indicator
                        key={sk.skill_id}
                        title={BUILTIN_LABELS[sk.skill_id] || sk.name || sk.skill_id}
                        icon={CircleCheck}
                        desc={sk.readiness?.reason || '暂无验证记录'}
                        state={healthLabel(sk.readiness)}
                        tone={
                          sk.readiness?.state === 'verified'
                            ? 'good'
                            : ['failed', 'blocked'].includes(sk.readiness?.state || '')
                              ? 'warn'
                              : ''
                        }
                        onClick={() => go('skills?skill=' + encodeURIComponent(sk.skill_id))}
                      />
                    ))}
                    <div className="dx-links">
                      <button onClick={() => go('services')}>服务状态 ↗</button>
                      <button onClick={() => go('logs')}>运行日志 ↗</button>
                      <button onClick={() => go('photos')}>照片库 ↗</button>
                    </div>
                  </div>
                </div>
                {visionTest}
              </div>
            ) : (
              <fieldset className="dx-content" disabled={!!busy}>
                {tab === 'recovery' && (
                  <Recovery
                    key={chat}
                    chat={chat}
                    notify={notify}
                    locked={dirty || !!busy}
                    photos={!!draft.image_capture}
                    state={recovery}
                  >
                    {toggle(
                      'recovery_enabled',
                      '断线后自动补收',
                      '工作台启动或微信恢复时按群检查，先处理实时消息',
                    )}
                    {(!!draft.recovery_enabled || invalid?.field === 'recovery_pages') && (
                      <div className="dx-fields">
                        {number('recovery_lookback_hours', '最多回看', 1, 168, '小时')}
                        {number('recovery_limit', '单次上限', 10, 500, '条')}
                        <div className="dx-wide">{precise('recovery_pages')}</div>
                      </div>
                    )}
                  </Recovery>
                )}
                {tab === 'continuity' && (
                  <div className="dx-columns dx-continuity">
                    <div>
                      <h3>
                        <MessageCircleMore size={17} />
                        跟进同一位群友
                      </h3>
                      {toggle('continuity_guard', '连续对话保护', '刚回复过的群友接着提问或发图时，优先核对上下文。')}
                      {precise('continuity_seconds')}
                      {toggle(
                        'semantic_followup',
                        '语义判断短追问',
                        rule?.semantic === false || !value('continuity_guard')
                          ? '请同时开启连续对话保护和本群语义判断。'
                          : '需开启本群语义判断。即使主动接话分数偏低，也可让模型判断对方在问谁。',
                      )}
                      {toggle('casual_brevity', '自然短答', '开启「自然语气」后，短问短答，优先回应新补充的条件。')}
                      <div className="dx-note">
                        <ShieldCheck size={16} />
                        <small>
                          {value('continuity_guard')
                            ? rule?.session_enabled === false || seconds === 0
                              ? '本群连续会话或追问已关闭，请先在自动接话中启用。'
                              : '需开启同人会话。保护时间不超过本群追问和会话保留时长。' +
                                (seconds > 0 && seconds < Number(value('continuity_seconds')) ? '目前最多 ' + seconds + ' 秒。' : '')
                            : '保护已关闭，保留当前时长。明确 @ 本人仍优先回复。'}
                        </small>
                      </div>
                      <div className="dx-links">
                        <button type="button" onClick={() => go(link)}>检查本群语义与频率设置 ↗</button>
                      </div>
                    </div>
                    <div>
                      <h3>
                        <BellRing size={17} />
                        异常提醒
                      </h3>
                      {toggle(
                        'missed_alerts',
                        '记录疑似漏回和异常提醒',
                        '在追踪中标记疑似漏回、慢识别、记忆和投递异常，提醒不会重发。',
                      )}
                      <div className="dx-fields">
                        {precise('reply_alert_seconds')}
                        {precise('vision_slow_seconds')}
                      </div>
                      {value('trace_enabled') === false && (
                        <div className="dx-error">本群未记录追踪。在「多群调度」开启后才能查看新提醒。</div>
                      )}
                      <div className="dx-note">
                        <Activity size={16} />
                        <small>
                          例如对方刚问完问题，又发了一张图并说“这个呢”。在追踪中可核对是否识别为追问、是否读取本图，以及微信是否回显。
                        </small>
                      </div>
                      <div className="dx-links">
                        <button type="button" onClick={adjustSpeed}>调整识别速度 →</button>
                        <button type="button" onClick={() => go('traces?chat=' + encodeURIComponent(chat) + '&filter=audit')}>
                          查看本群提醒 ↗
                        </button>
                      </div>
                    </div>
                  </div>
                )}
                {tab === 'habits' && (
                  <div className="dx-columns dx-habits">
                    <div className="dx-topic">
                      <div className="dx-topic-head">
                        <h3 id="dx-topic-heading">
                          <MessageCircleMore size={17} />
                          跟话题
                        </h3>
                        <div className="dx-switcher" role="group" aria-labelledby="dx-topic-heading">
                          {topicModes.map(([mode, label]) => (
                            <button
                              key={mode}
                              type="button"
                              aria-pressed={topicMode[0] === mode}
                              onClick={() => set('topic_mode', mode)}
                            >
                              {label}
                            </button>
                          ))}
                        </div>
                      </div>
                      <small aria-live="polite">
                        {topicMode[0] === 'observe'
                          ? '只记录哪些闲聊适合参与，不会因此发言。'
                          : topicMode[0] === 'auto'
                            ? '没人发新消息就不接话，不会定时主动发言。'
                            : '默认关闭。可先观察本群闲聊，再决定是否接话。'}
                      </small>
                      {toggle('natural_chat', '自然参与群聊', '公开提问也会考虑兴趣、上次发言和已有回答。')}
                      {followingTopics && (
                        <>
                          <small className="dx-topic-status" data-tone={topicReady ? 'good' : 'warn'}>
                            {topicReady
                              ? '自然参与群聊、氛围判断和语义判断均已开启。'
                              : '暂不能跟话题，请开启' + missingTopicRequirements.join('、') + '。'}
                            {(rule?.atmosphere_enabled === false || rule?.semantic !== true || rule?.quote_mode === 'off') && (
                              <button type="button" onClick={() => go(link)}>
                                检查本群策略 ↗
                              </button>
                            )}
                          </small>
                          {toggle('topic_dynamic_enabled', '动态接话意愿')}
                          {dynamic && (
                            <details className="dx-tune">
                              <summary>
                                调整积极度与门槛
                                <span>
                                  {value('topic_activity_pct')}% · {value('topic_floor_pct')}–{value('topic_ceiling_pct')}%
                                </span>
                              </summary>
                              <small>积极度越高越愿意接话。兴趣权重控制匹配话题时门槛的调整幅度。</small>
                              <div className="dx-topic-limits dx-topic-criteria">{dynamicFields.map(precise)}</div>
                            </details>
                          )}
                          {toggle('topic_preview_enabled', '记录候选句', '先拟一句，再判断是否值得发。关闭后仍会判断，后续不记录候选内容。')}
                          {toggle('topic_pair_enabled', '参与两位群友的公开讨论')}
                          <div className="dx-topic-sources" role="group" aria-label="跟话题的消息类型">
                            {topicSources.map(([key, label]) => toggle(key, label))}
                          </div>
                          <small>
                            只根据已核实的内容接话。仅有标题、缩略图或折叠预览时，不推测正文和图片细节。
                          </small>
                          <details className="dx-tune">
                            <summary>
                              节奏与置信度
                              <span>间隔 {value('topic_gap_minutes')} 分钟 · 基准 {value('topic_confidence_pct')}%</span>
                            </summary>
                            <small>
                              {dynamic
                                ? '以最低置信度为基准，结合群聊热度、兴趣和打扰风险调整门槛。'
                                : '采用固定门槛，最低置信度越高，接话越谨慎。'}
                            </small>
                            <div className="dx-topic-limits dx-topic-criteria">{topicCriteria.map(precise)}</div>
                            <div className="dx-topic-limits">{topicLimits.map(precise)}</div>
                          </details>
                          <small>
                            必须用微信原生引用，无法确认原消息就不发。
                            {lowerLimit
                              ? '受本群策略限制，每小时最多 ' + hourlyLimit + ' 次。'
                              : '主动接话每小时最多 ' + (value('topic_hourly_limit') || '—') + ' 次。'}
                            @ 本人和引用本人必回，不受此限制。
                          </small>
                        </>
                      )}
                    </div>
                    <TopicInsights
                      key={chat}
                      chat={chat}
                      preview={!!value('topic_preview_enabled') && data.settings.topic_preview_enabled !== false}
                      learning={learning}
                      topics={topics}
                      onAdd={(next) => set('topic_interest', next)}
                    >
                      <label className="dx-select" htmlFor="dx-topic_interest">
                        <span>
                          偏好话题 <small>{topicLength} / 160 字</small>
                        </span>
                        <textarea
                          id="dx-topic_interest"
                          rows={2}
                          aria-label="偏好话题"
                          value={topics}
                          aria-invalid={invalidTopic}
                          aria-describedby="dx-topic-help"
                          placeholder="例如 摄影、徒步、天文"
                          onChange={(e) => set('topic_interest', e.target.value)}
                        />
                        <small id="dx-topic-help">
                          每个词 2 至 24 字，用逗号、顿号、分号或换行分隔。
                        </small>
                      </label>
                      {followingTopics && (
                        <>
                          {toggle('topic_learn_enabled', '自动学习本群兴趣')}
                          {learning && (
                            <details className="dx-tune">
                              <summary>
                                调整学习范围
                                <span>近 {value('topic_profile_days')} 天 · 至少 {value('topic_learn_min')} 次</span>
                              </summary>
                              <small>根据本群的公开讨论学习，合并同一人短时间内的重复提及。</small>
                              <div className="dx-topic-limits dx-topic-criteria">{learningFields.map(precise)}</div>
                            </details>
                          )}
                        </>
                      )}
                    </TopicInsights>
                    <details className="dx-extra dx-participation">
                      <summary>
                        <MessagesSquare size={17} />
                        <span>
                          公开提问评分
                          <small>兴趣 +{value('interest_bonus')} · 已获答复 −{value('answered_penalty')}</small>
                        </span>
                      </summary>
                      <div className="dx-fields">
                        {precise('interest_bonus')}
                        {precise('answered_penalty')}
                        {precise('quiet_minutes')}
                        {precise('quiet_bonus')}
                      </div>
                      <div className="dx-note">
                        <Sparkles size={16} />
                        <small>
                          {value('natural_chat')
                            ? '加减分只影响参与意愿，仍遵守本群门槛、名单和频率限制。'
                            : '自然参与已关闭，保留以上设置，继续使用原有评分。'}
                        </small>
                      </div>
                    </details>
                    <details className="dx-extra dx-quotes">
                      <summary>
                        <Quote size={17} />
                        <span>
                          微信原生引用
                          <small>
                            优先引用 · {value('quote_direct') ? '@ 本人' : ''}
                            {value('quote_direct') && value('quote_image') ? '、' : ''}
                            {value('quote_image') ? '看图提问' : !value('quote_direct') ? '关闭' : ''}
                          </small>
                        </span>
                      </summary>
                      {toggle('quote_direct', '@ 本人优先引用', '默认关闭。开启后优先引用点名提问的原文。')}
                      {toggle('quote_image', '看图提问优先引用', '默认开启。优先引用可核验的看图问题。')}
                      <small className="dx-tip">
                        仅在「穿插时引用」模式下生效。选择「不引用」时，必须引用才能确认对象的回复会保留为草稿。
                      </small>
                      <div className="dx-links">
                        <button type="button" onClick={() => go(link)}>
                          本群引用与评分设置 ↗
                        </button>
                      </div>
                    </details>
                    <details className="dx-extra dx-reply">
                      <summary>
                        <RefreshCw size={17} />
                        <span>
                          明确 @ 本人的重试
                          <small>{value('direct_retry_seconds')} 秒内最多重试 {value('direct_retry_limit')} 次</small>
                        </span>
                      </summary>
                      <div className="dx-fields">
                        {precise('direct_retry_limit')}
                        {precise('direct_retry_seconds')}
                      </div>
                      <div className="dx-note">
                        <ShieldCheck size={17} />
                        <small>
                          保留 @ 本人必回。仅在确定尚未提交给微信时重试。若已发送或结果不明，不自动重发。
                        </small>
                      </div>
                      <div className="dx-links">
                        <button type="button" onClick={() => go('traces?chat=' + encodeURIComponent(chat))}>
                          核对投递过程 ↗
                        </button>
                      </div>
                    </details>
                  </div>
                )}
                {tab === 'vision' && (
                  <>
                    <div className="dx-switcher" role="group" aria-label="图片设置分区">
                      {visionSections.map(([id, name]) => (
                        <button
                          type="button"
                          key={id}
                          aria-pressed={id === visionSection}
                          onClick={() => setVisionSection(id)}
                        >
                          {name}
                        </button>
                      ))}
                    </div>
                    {visionSection === 'pair' && (
                      <div className="dx-columns">
                        <div>
                          <h3>
                            <Camera size={17} />
                            接收与分析
                          </h3>
                          {toggle(
                            'image_capture',
                            '自动获取微信原图',
                            '仅处理新到达且发言人可确认的群图片。暂停接话后停止采集。',
                          )}
                          {toggle('image_analyze', '自动分析本群照片', '已保存的图片也可在照片库手动分析。')}
                          {toggle(
                            'image_casual',
                            '自然看图回复',
                            '按群聊语气回应图片，群里的接话规则仍然生效。',
                          )}
                          <div className="dx-fields">
                            {precise('image_max_edge')}
                            {precise('image_capture_retries')}
                          </div>
                        </div>
                        <div>
                          <h3>
                            <Images size={17} />
                            图片处理与追问
                          </h3>
                          <div className="dx-fields">
                            {precise('image_question_wait_ms')}
                            {precise('image_late_seconds')}
                            {precise('image_merge_ms')}
                            {precise('image_followup_seconds')}
                          </div>
                          <div className="dx-links">
                            <button type="button" onClick={() => move('recall')}>调整近期图片数量 →</button>
                            <button type="button" onClick={() => move('continuity')}>设置连续对话保护 →</button>
                          </div>
                        </div>
                      </div>
                    )}
                    {visionSection === 'speed' && (
                      <div className="dx-columns">
                        <div>
                          <h3>
                            <Gauge size={17} />
                            快速识别
                          </h3>
                          {toggle('vision_fast', '简单图片快速识别', '让本地视觉模型为简单图片生成简短描述。')}
                          {precise('vision_fast_tokens')}
                          <div className="dx-note">
                            <ScanEye size={16} />
                            <small>
                              {draft.image_engine !== 'local_vlm'
                                ? '此选项仅适用于本地视觉模型。切换引擎后仍会保留设置。'
                                : String(draft.image_prompt || '').trim()
                                  ? '本群设置了识图要求，优先使用自定义提示。清空识图要求后才能使用快速识别。'
                                  : '输出上限影响生成时长。需要阅读小字或复杂内容时，建议保留充足的输出空间。'}
                            </small>
                          </div>
                        </div>
                        <div>
                          <h3>
                            <Workflow size={17} />
                            处理顺序
                          </h3>
                          {toggle('vision_priority', '看图提问优先', '本地视觉队列优先处理明确的看图请求，不中断正在识别的图片。')}
                          {precise('vision_wait_seconds')}
                          <small>
                            {draft.image_engine !== 'ocr' && '推理超时 ' + draft.image_timeout_seconds + ' 秒 · '}
                            本群生成时限 {draft.async_plan_timeout_seconds} 秒
                          </small>
                          {Number(value('vision_wait_seconds')) >= Number(draft.async_plan_timeout_seconds) && (
                            <p className="dx-error">等待上限已达到本群生成时限，请给生成回复留出时间。</p>
                          )}
                          <div className="dx-links">
                            <button type="button" onClick={() => move('queue')}>调整本群生成时限 →</button>
                            <button type="button" onClick={() => move('continuity')}>设置慢识别提醒 →</button>
                          </div>
                        </div>
                      </div>
                    )}
                    {visionSection === 'model' && (
                      <div className="dx-columns">
                        <div>
                          <h3>
                            <ScanEye size={17} />
                            模型选择
                          </h3>
                          <label className="dx-select">
                            分析引擎
                            <select
                              value={String(draft.image_engine)}
                              onChange={(e) => set('image_engine', e.target.value)}
                            >
                              <option value="local_vlm">本地视觉模型</option>
                              <option value="ocr">本地 OCR · 仅文字</option>
                              <option value="custom">自定义视觉模型 · 使用图片理解配置</option>
                            </select>
                          </label>
                          <small>
                            {draft.image_engine === 'custom'
                              ? '原图可能发往外部模型，请核对技能管理中的地址与权限。'
                              : draft.image_engine === 'ocr'
                                ? '只识别中英文文字，不理解场景。'
                                : '原图交给本地模型。启用记忆后，相关文字描述可能用于对话模型。'}
                          </small>
                          {!data.vision.automatic && (
                            <p className="dx-error">请在技能管理中开启图片理解与自动处理。</p>
                          )}
                        </div>
                        <div>
                          <h3>
                            <ScanEye size={17} />
                            分析边界
                          </h3>
                          <div className="dx-fields">
                            {number('image_max_mb', '原图上限', 1, 8, 'MB')}
                            {number('image_window_seconds', '同一人关联时长', 30, 300, '秒')}
                            {draft.image_engine !== 'ocr' && (
                              <>
                                {number('image_timeout_seconds', '推理超时', 10, 120, '秒')}
                                {number('image_max_tokens', '输出上限', 64, 512, '令牌')}
                              </>
                            )}
                          </div>
                          {draft.image_engine !== 'ocr' && (
                            <label className="dx-select">
                              本群识图要求
                              <textarea
                                value={String(draft.image_prompt)}
                                rows={3}
                                maxLength={500}
                                onChange={(e) => set('image_prompt', e.target.value)}
                                placeholder="留空使用引擎默认提示，例如优先提取时间、地点与票价"
                              />
                            </label>
                          )}
                        </div>
                      </div>
                    )}
                    {draft.image_engine !== 'ocr' && visionTest}
                  </>
                )}
                {tab === 'recall' && (
                  <>
                    <div className="dx-columns">
                      <div>
                        <h3>
                          <BrainCircuit size={17} />
                          可用来源
                        </h3>
                        {toggle(
                          'recall_enabled',
                          '启用本群长期记忆',
                          '按当前对话和成员检索。未命中或超时仍可正常接话。',
                        )}
                        <div className="dx-fields">
                          {recallOptions.map(([k, label]) => toggle(k, label))}
                        </div>
                        <small>
                          双层召回：本人层严格匹配当前发言者；开启「本群公共记录」后，群内公开决定与其他成员公开发言会明确标注发言人和时间，不与本人偏好混淆。
                        </small>
                        <h3 className="dx-subtitle">
                          <Images size={17} />
                          看图追问
                        </h3>
                        {precise('image_context_limit')}
                        {(!draft.recall_enabled || !draft.recall_images || !draft.image_capture || !draft.image_analyze || !value('image_casual')) && (
                          <small>图片追问需要本群长期记忆、图片描述以及原图采集、自动分析和自然看图回复共同开启。</small>
                        )}
                      </div>
                      <div>
                        <h3>
                          <Gauge size={17} />
                          筛选与排序
                        </h3>
                        <div className="dx-fields">
                          {number('recall_limit', '召回上限', 1, 12, '条')}
                          {number('recall_days', '回溯范围', 1, 365, '天')}
                          {number('recall_min_score_pct', '相关度下限', 0, 100, '%')}
                          {number('recall_half_life_days', '时间半衰期', 1, 365, '天')}
                          {number('recall_min_confidence_pct', '置信度下限', 0, 100, '%')}
                        </div>
                        <small>
                          置信度用于事实、事件和成员画像。半衰期越短，越偏向近期内容。启用后，超过 30
                          天的回溯范围会相应延长本群消息副本保存期，已清理的消息无法恢复。
                        </small>
                        <h3 className="dx-subtitle">
                          <RefreshCw size={17} />
                          读取异常
                        </h3>
                        <div className="dx-fields">
                          {precise('recall_retries')}
                          {precise('recall_retry_ms')}
                        </div>
                      </div>
                    </div>
                    {evidence}
                  </>
                )}
                {tab === 'queue' && (
                  <>
                    <div className="dx-columns">
                      <div>
                        <h3>
                          <Workflow size={17} />
                          本群处理队列
                        </h3>
                        {toggle(
                          'window_monitor',
                          '独立群窗口监听',
                          '默认开启。仅为主列表可见且自动发送的群尝试打开独立窗口。',
                        )}
                        {toggle(
                          'room_isolation',
                          '群窗口隔离',
                          '默认开启。其他群的弹窗不妨碍读取本群，发送前仍检查所有弹窗。',
                        )}
                        {toggle(
                          'trace_enabled',
                          '记录消息处理过程',
                          '默认开启。记录阶段、发言人、耗时和结果，不记录消息正文。',
                        )}
                        {number('async_queue_limit', '等待容量', 1, 32, '批')}
                        {number('async_queue_ttl_seconds', '排队有效期', 15, 600, '秒')}
                        {number('async_plan_timeout_seconds', '单次生成时限', 10, 180, '秒')}
                        <small>
                          各群可并行生成。微信桌面按顺序操作，投递前重新确认群与引用。@ 本人优先。
                        </small>
                        {draft.image_analyze &&
                          Number(draft.image_timeout_seconds) >= Number(draft.async_plan_timeout_seconds) && (
                            <small className="dx-error">
                              建议将单次生成时限设得比视觉超时更长，给图片回复留出处理时间。
                            </small>
                          )}
                      </div>
                      <div>
                        <h3>
                          <Activity size={17} />
                          本次运行
                        </h3>
                        {a ? (
                          <>
                            <div className="dx-stats">
                              {Object.entries({
                                状态: phase[a.phase] || a.phase,
                                等待批次: a.queued,
                                优先批次: a.priority_queued,
                                最长等待: a.oldest_seconds + ' 秒',
                                完成: a.completed,
                                过期: a.expired,
                                失败: a.failed,
                                拒绝: a.rejected,
                                上次用时: fmt(a.last_ms || 0),
                              }).map(([k, v]) => (
                                <div key={k}>
                                  <small>{k}</small>
                                  <strong>{v}</strong>
                                </div>
                              ))}
                            </div>
                            {a.last_error && (
                              <p role="alert" className="dx-error">
                                {a.last_error}
                              </p>
                            )}
                          </>
                        ) : (
                          <small>等待队列初始化</small>
                        )}
                        <h3 className="dx-subtitle">
                          <ShieldCheck size={17} />
                          窗口恢复与去重
                        </h3>
                        <div className="dx-fields">
                          {precise('room_recovery_seconds')}
                          {precise('feed_dedup_seconds')}
                        </div>
                        <div className="dx-links">
                          <button type="button" onClick={() => go(link)}>
                            设置同群对话人数与引用 ↗
                          </button>
                        </div>
                      </div>
                    </div>
                  </>
                )}
              </fieldset>
            )}
            {(tab !== 'overview' || dirty) && (
              <footer>
                {invalid && (
                  <p role="alert" className="dx-invalid">
                    {invalid.error}
                    <button
                      type="button"
                      onClick={() => {
                        if (['vision_wait_seconds', 'vision_fast_tokens'].includes(invalid.field)) adjustSpeed()
                        else move(invalid.tab)
                        requestAnimationFrame(() => {
                          const input = document.getElementById('dx-' + invalid.field)
                          const panel = input?.closest('details')
                          if (panel) panel.open = true
                          input?.focus()
                        })
                      }}
                    >
                      前往{tabs.find(([id]) => id === invalid.tab)?.[1]}修正
                    </button>
                  </p>
                )}
                <small>
                  {dirty
                    ? '共 ' + Object.keys(diff).length + ' 项未保存，保存后会重置本群待处理任务'
                    : '设置仅影响「' + chat + '」，@ 本人必回规则保留'}
                </small>
                <button className="btn" disabled={!dirty || !!busy} onClick={() => setDraft(data.settings)}>
                  撤销
                </button>
                <button
                  className="btn primary"
                  disabled={!dirty || !!busy || !!invalid}
                  onClick={() => run('save')}
                >
                  <Save size={15} />
                  {busy === 'save' ? '正在保存…' : '保存本群设置'}
                </button>
              </footer>
            )}
          </>
        )}
      </section>
    </div>
  )
}
