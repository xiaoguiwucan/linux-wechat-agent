import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { ChangeEvent, FormEvent, ReactNode } from 'react'
import {
  AlertTriangle,
  Bot,
  CheckCircle2,
  ChevronDown,
  Copy,
  Hammer,
  Loader2,
  MessageSquareQuote,
  Power,
  PowerOff,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  ShieldCheck,
  Sparkles,
  Tags,
  UserRound,
  Users,
  Wand2,
} from 'lucide-react'
import { api, type Notify } from './api'
import './Persona.css'

type Json = Record<string, unknown>

interface AgentConfig {
  name?: string
  aliases?: string[] | string
  personality?: string
  safety_policy?: string
  enabled?: boolean
  style_rewrite_enabled?: boolean
  [key: string]: unknown
}

interface AppConfig {
  agent?: AgentConfig
  style_personas?: Record<string, unknown>
  [key: string]: unknown
}

interface StatusLite {
  config?: AppConfig
}

interface ChatItem {
  username: string
  is_group?: number | boolean
  display_name?: string
}

interface ChatsResp {
  chats?: ChatItem[]
}

interface QualityScore {
  total?: number
  [key: string]: unknown
}

interface PersonaPerson {
  person_key: string
  chat_username?: string
  rank?: number
  display_name?: string
  avatar_url?: string
  level?: string
  text_message_count?: number
  message_count?: number
  quality_score?: QualityScore
  sample_status?: string
  has_card?: boolean
}

interface BuildState {
  running?: boolean
  total?: number
  done?: number
  current?: string
}

interface StylePersonasPayload {
  top10?: PersonaPerson[]
  selected_person_key?: string
  cards?: Record<string, Json | null>
  build_state?: BuildState
  settings?: Record<string, unknown>
  chat_display_name?: string
  chat_username?: string
}

interface RebuildFailure {
  display_name?: string
  person_key?: string
  error?: string
}

interface RebuildResp {
  results?: { ok?: boolean }[]
  failures?: RebuildFailure[]
}

interface EvidenceItem {
  scene?: string
  score?: number
  text?: string
  reason?: string
}

interface EvidenceResp {
  evidence?: EvidenceItem[]
}

interface RewriteResp {
  original?: string
  rewrite?: string
  style_persona?: {
    style_score?: number
    style_notes?: string
    overuse_warnings?: string[]
    evidence?: EvidenceItem[]
  }
}

interface AgentForm {
  name: string
  aliases: string
  personality: string
  safety: string
  enabled: boolean
  style_rewrite_enabled: boolean
}

type FieldKind = 'bool' | 'num'

interface StyleDraft {
  kinds: Record<string, FieldKind>
  values: Record<string, string | boolean>
  order: string[]
}

type Busy = 'rebuild' | 'select' | 'disable' | 'evidence' | 'rewrite' | null

type Output =
  | { kind: 'info'; text: string }
  | { kind: 'error'; text: string }
  | { kind: 'evidence'; items: EvidenceItem[] }
  | { kind: 'rewrite'; data: RewriteResp }
  | { kind: 'rebuild'; ok: number; failures: RebuildFailure[] }

const SECRET_RE = /(api[_-]?key|token|secret|password|passwd|cookie|credential|auth)/i

const STYLE_LABELS: Record<string, string> = {
  enabled: '启用群人格库',
  rewrite_enabled: '按已选人格改写',
  auto_refresh_enabled: '自动刷新人格卡',
  show_evidence: '展示参考原话',
  refresh_interval_hours: '刷新间隔（小时）',
  min_text_messages: '最少文本样本',
  strength: '改写强度（0–1）',
  max_reply_chars: '改写字数上限',
}

const STYLE_RANGES: Record<string, [number, number]> = {
  refresh_interval_hours: [1, 720],
  min_text_messages: [20, 2000],
  strength: [0, 1],
  max_reply_chars: [40, 1200],
}

const CARD_LABELS: Record<string, string> = {
  summary: '风格概述',
  tags: '风格标签',
  rhythm_profile: '表达节奏',
  scene_profiles: '场景习惯',
  signature_patterns: '典型句式',
  tone_rules: '语气偏好',
  style_markers: '常用词',
  topic_affinity: '常聊话题',
  evidence_clusters: '参考原话',
  overuse_guard: '避免重复',
  do_rules: '建议',
  dont_rules: '避免',
  persona: '人设',
  persona_summary: '人设概述',
  tone: '语气',
  style: '风格',
  voice: '说话方式',
  catchphrases: '口头禅',
  common_phrases: '常用短语',
  phrases: '常用表达',
  vocabulary: '用词',
  emoji: '表情习惯',
  emojis: '表情习惯',
  punctuation: '标点习惯',
  sentence_length: '句长',
  length: '长度',
  rhythm: '节奏',
  topics: '常聊话题',
  interests: '兴趣',
  dos: '建议',
  donts: '避免',
  taboo: '禁忌',
  taboos: '禁忌',
  avoid: '避免',
  examples: '示例原话',
  samples: '示例原话',
  scenes: '场景',
  habits: '习惯',
  humor: '幽默感',
  formality: '正式度',
  quality_score: '质量分',
  level: '等级',
  updated_at: '更新时间',
  built_at: '构建时间',
  rules: '规则',
  signature: '标志表达',
}

const QUALITY_LABELS: Record<string, string> = {
  total: '总分',
  sample_score: '样本量',
  distinctiveness_score: '辨识度',
  evidence_score: '原话依据',
  llm_score: '模型解析',
  label: '评级',
}

const QUALITY_MAX: Record<string, number> = {
  sample_score: 35,
  distinctiveness_score: 32,
  evidence_score: 18,
  llm_score: 15,
}
const CARD_HIDE = new Set([
  'person_key',
  'display_name',
  'avatar_url',
  'rank',
  'distill_version',
  'quality_score',
])

const EMPTY_FORM: AgentForm = {
  name: '',
  aliases: '',
  personality: '',
  safety: '',
  enabled: false,
  style_rewrite_enabled: false,
}

const EMPTY_DRAFT: StyleDraft = { kinds: {}, values: {}, order: [] }

const nf = new Intl.NumberFormat('zh-CN')

function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}

function fmt(n: unknown): string {
  const v = Number(n)
  return Number.isFinite(v) ? nf.format(v) : '0'
}

function clampPct(n: unknown): number {
  const v = Number(n)
  if (!Number.isFinite(v)) return 0
  return Math.max(0, Math.min(100, v))
}

function initial(name: string): string {
  const s = name.trim()
  return s ? (Array.from(s)[0] ?? '?').toUpperCase() : '?'
}

function parseAliases(s: string): string[] {
  return Array.from(
    new Set(
      s
        .split(/[,，、;；\n]/)
        .map((x) => x.trim())
        .filter(Boolean),
    ),
  )
}

function aliasesToText(a: unknown): string {
  if (Array.isArray(a)) return a.map(String).join('，')
  if (typeof a === 'string') return a
  return ''
}

function agentToForm(a: AgentConfig = {}): AgentForm {
  return {
    name: typeof a.name === 'string' ? a.name : '',
    aliases: aliasesToText(a.aliases),
    personality: typeof a.personality === 'string' ? a.personality : '',
    safety: typeof a.safety_policy === 'string' ? a.safety_policy : '',
    enabled: a.enabled !== false,
    style_rewrite_enabled: a.style_rewrite_enabled !== false,
  }
}

// The server also stores per-group identities here. Those must never be
// round-tripped through the preferences form.
function styleToDraft(src: Json = {}): StyleDraft {
  const kinds: Record<string, FieldKind> = {}
  const values: Record<string, string | boolean> = {}
  for (const key of Object.keys(STYLE_LABELS)) {
    const v = src?.[key]
    if (STYLE_RANGES[key] && typeof v === 'number') {
      kinds[key] = 'num'
      values[key] = String(v)
    } else if (!STYLE_RANGES[key] && typeof v === 'boolean') {
      kinds[key] = 'bool'
      values[key] = v
    }
  }
  return { kinds, values, order: Object.keys(kinds) }
}

function checkedPersonas(data: StylePersonasPayload, group: string): StylePersonasPayload {
  if (!group || data.chat_username !== group) throw new Error('群聊信息不一致，请重新加载')
  const top10 = Array.isArray(data.top10)
    ? data.top10.filter(
        (p) =>
          typeof p?.person_key === 'string' &&
          p.person_key &&
          (!p.chat_username || p.chat_username === group),
      )
    : []
  return { ...data, top10 }
}

function safeJson(v: unknown): string {
  try {
    return JSON.stringify(v, (k: string, val: unknown) => (k && SECRET_RE.test(k) ? '[已隐藏]' : val), 2)
  } catch {
    return ''
  }
}

function textOf(v: unknown): string {
  if (v === null || v === undefined) return ''
  if (typeof v === 'string') return v
  if (typeof v === 'number' || typeof v === 'boolean') return String(v)
  if (typeof v === 'object') {
    const o = v as Json
    for (const k of ['text', 'content', 'example', 'phrase', 'value', 'name', 'desc', 'description']) {
      const x = o[k]
      if (typeof x === 'string' && x) return x
    }
    return safeJson(v)
  }
  return ''
}

function levelClass(level: string | undefined): string {
  if (['水王', '超神', 'SSS', 'SS'].includes(level ?? '')) return 's'
  const l = (level ?? 'D').trim().toLowerCase()
  return /^[sabcd]$/.test(l) ? l : 'd'
}

function Avatar({ name, url, size = 'md' }: { name: string; url?: string; size?: 'md' | 'lg' }) {
  const [failed, setFailed] = useState(false)
  return (
    <span className={`pp-avatar pp-avatar-${size}`} aria-hidden="true">
      {url?.startsWith('/api/avatar/') && !failed ? (
        <img src={url} alt="" referrerPolicy="no-referrer" loading="lazy" onError={() => setFailed(true)} />
      ) : (
        initial(name)
      )}
    </span>
  )
}

function Toggle({
  checked,
  onChange,
  label,
  hint,
  disabled,
}: {
  checked: boolean
  onChange: (value: boolean) => void
  label: string
  hint?: string
  disabled?: boolean
}) {
  const handle = (e: ChangeEvent<HTMLInputElement>): void => onChange(e.target.checked)
  return (
    <label className={`pp-toggle${disabled ? ' is-disabled' : ''}`}>
      <input type="checkbox" checked={checked} onChange={handle} disabled={disabled} />
      <span className="pp-switch" aria-hidden="true" />
      <span className="pp-toggle-text">
        <strong>{label}</strong>
        {hint && <em>{hint}</em>}
      </span>
    </label>
  )
}

function Field({
  label,
  icon,
  hint,
  children,
}: {
  label: string
  icon?: ReactNode
  hint?: ReactNode
  children: ReactNode
}) {
  return (
    <label className="pp-field">
      <span className="pp-label">
        {icon}
        {label}
      </span>
      {children}
      {hint && <span className="pp-hint">{hint}</span>}
    </label>
  )
}

function CardValue({ value }: { value: unknown }) {
  if (Array.isArray(value)) {
    const primitive = value.every((x) => typeof x === 'string' || typeof x === 'number')
    if (primitive) {
      return (
        <div className="pp-chips">
          {value.slice(0, 18).map((x, i) => (
            <span key={i} className="pp-chip">
              {String(x)}
            </span>
          ))}
          {value.length > 18 && <span className="pp-chip pp-chip-more">+{value.length - 18}</span>}
        </div>
      )
    }
    return (
      <ul className="pp-quote-list">
        {value.slice(0, 5).map((x, i) => (
          <li key={i}>{textOf(x)}</li>
        ))}
        {value.length > 5 && <li className="pp-more">还有 {value.length - 5} 条…</li>}
      </ul>
    )
  }
  if (value && typeof value === 'object') {
    const ents = Object.entries(value as Json)
      .filter(([k, v]) => !SECRET_RE.test(k) && v !== null && v !== undefined && v !== '')
      .slice(0, 8)
    return (
      <dl className="pp-kv">
        {ents.map(([k, v]) => (
          <div key={k}>
            <dt>{CARD_LABELS[k] ?? QUALITY_LABELS[k] ?? k}</dt>
            <dd>{Array.isArray(v) ? v.map(textOf).join('、') : textOf(v)}</dd>
          </div>
        ))}
      </dl>
    )
  }
  return <p className="pp-card-text">{textOf(value)}</p>
}

function CardView({ card }: { card: Json }) {
  const entries = Object.entries(card).filter(([k, v]) => {
    if (CARD_HIDE.has(k) || SECRET_RE.test(k)) return false
    if (v === null || v === undefined || v === '') return false
    if (Array.isArray(v)) return v.length > 0
    if (typeof v === 'object') return Object.keys(v as Json).length > 0
    return true
  })
  const shown = entries.slice(0, 12)
  return (
    <div className="pp-cardview">
      {shown.length === 0 && <div className="pp-empty-mini">人格卡暂无可展示字段</div>}
      {shown.map(([k, v]) => (
        <section key={k} className="pp-cv-item">
          <h4>{CARD_LABELS[k] ?? k}</h4>
          <CardValue value={v} />
        </section>
      ))}
      <details className="pp-raw">
        <summary>
          <ChevronDown size={14} />
          查看完整人格卡 JSON
          {entries.length > shown.length ? `（另有 ${entries.length - shown.length} 项）` : ''}
        </summary>
        <pre>{safeJson(card)}</pre>
      </details>
    </div>
  )
}

function OutputView({ output, onCopy }: { output: Output; onCopy: (text: string) => void }) {
  if (output.kind === 'info') {
    return (
      <div className="pp-out pp-out-info">
        <CheckCircle2 size={16} />
        <p>{output.text}</p>
      </div>
    )
  }
  if (output.kind === 'error') {
    return (
      <div className="pp-out pp-out-error">
        <AlertTriangle size={16} />
        <p>{output.text}</p>
      </div>
    )
  }
  if (output.kind === 'rebuild') {
    return (
      <div className={`pp-out ${output.failures.length ? 'pp-out-warn' : 'pp-out-info'}`}>
        {output.failures.length ? <AlertTriangle size={16} /> : <CheckCircle2 size={16} />}
        <div className="pp-out-body">
          <p>
            Top10 构建完成：成功 <b>{output.ok}</b>，失败 <b>{output.failures.length}</b>
          </p>
          {output.failures.length > 0 && (
            <ul className="pp-fail-list">
              {output.failures.map((f, i) => (
                <li key={`${f.person_key ?? 'f'}-${i}`}>
                  <strong>{f.display_name || f.person_key || '未知成员'}</strong>
                  <span>{f.error || '未知错误'}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
    )
  }
  if (output.kind === 'evidence') {
    if (!output.items.length) {
      return (
        <div className="pp-out pp-out-warn">
          <AlertTriangle size={16} />
          <p>没有检索到可用原话。</p>
        </div>
      )
    }
    return (
      <ol className="pp-evidence">
        {output.items.map((item, i) => (
          <li key={i}>
            <div className="pp-ev-meta">
              <span className="pp-ev-scene">{item.scene || '场景'}</span>
              <span className="pp-ev-score">{fmt(item.score ?? 0)} 分</span>
            </div>
            <p className="pp-ev-text">{item.text || ''}</p>
            {item.reason && <p className="pp-ev-reason">{item.reason}</p>}
          </li>
        ))}
      </ol>
    )
  }
  const data = output.data
  const sp = data.style_persona ?? {}
  const score = clampPct(sp.style_score ?? 0)
  const rewrite = data.rewrite ?? ''
  return (
    <div className="pp-rewrite">
      <div className="pp-rw-block">
        <span className="pp-rw-tag">原句</span>
        <p>{data.original ?? ''}</p>
      </div>
      <div className="pp-rw-block pp-rw-main">
        <span className="pp-rw-tag">贴脸版</span>
        <p>{rewrite || '（无改写结果）'}</p>
        {rewrite && (
          <button type="button" className="btn pp-btn-ghost pp-btn-xs" onClick={() => onCopy(rewrite)}>
            <Copy size={13} />
            复制
          </button>
        )}
      </div>
      <div className="pp-meter">
        <div className="pp-meter-head">
          <span>像真度</span>
          <strong>{fmt(sp.style_score ?? 0)} / 100</strong>
        </div>
        <div className="pp-meter-track">
          <span style={{ width: `${score}%` }} />
        </div>
      </div>
      <p className="pp-rw-note">
        <b>说明：</b>
        {sp.style_notes || '无'}
      </p>
      {sp.overuse_warnings && sp.overuse_warnings.length > 0 && (
        <div className="pp-rw-warn">
          <AlertTriangle size={14} />
          <span>{sp.overuse_warnings.join('；')}</span>
        </div>
      )}
      {sp.evidence && sp.evidence.length > 0 && (
        <details className="pp-raw" open>
          <summary>
            <ChevronDown size={14} />
            参考原话（{sp.evidence.length}）
          </summary>
          <ol className="pp-ref-list">
            {sp.evidence.map((e, i) => (
              <li key={i}>{e.text || ''}</li>
            ))}
          </ol>
        </details>
      )}
    </div>
  )
}

export function Persona({ notify }: { notify: Notify }) {
  const notifyRef = useRef<Notify>(notify)
  useEffect(() => {
    notifyRef.current = notify
  }, [notify])

  const [section, setSection] = useState<'基础人格' | '风格设置' | '群人格库'>('基础人格')
  const [booting, setBooting] = useState(true)
  const [bootError, setBootError] = useState('')
  const [config, setConfig] = useState<AppConfig | null>(null)
  const [form, setForm] = useState<AgentForm>(EMPTY_FORM)
  const [draft, setDraft] = useState<StyleDraft>(EMPTY_DRAFT)
  const [agentBase, setAgentBase] = useState('')
  const [styleBase, setStyleBase] = useState('')
  const [saving, setSaving] = useState(false)

  const [chats, setChats] = useState<ChatItem[]>([])
  const [chatFilter, setChatFilter] = useState('')
  const [chatError, setChatError] = useState('')
  const [chat, setChat] = useState('')
  const chatRef = useRef('')
  const [personas, setPersonas] = useState<StylePersonasPayload | null>(null)
  const [personaLoading, setPersonaLoading] = useState<'load' | 'refresh' | null>(null)
  const [personaError, setPersonaError] = useState('')
  const [selectedKey, setSelectedKey] = useState('')
  const [busy, setBusy] = useState<Busy>(null)
  const [testMessage, setTestMessage] = useState('')
  const [testReply, setTestReply] = useState('')
  const [output, setOutput] = useState<Output | null>(null)
  const reqId = useRef(0)

  const applyConfig = useCallback((cfg: AppConfig): void => {
    const f = agentToForm(cfg.agent)
    const d = styleToDraft(cfg.style_personas)
    setConfig(cfg)
    setForm(f)
    setDraft(d)
    setAgentBase(JSON.stringify(f))
    setStyleBase(JSON.stringify(d.values))
  }, [])

  const loadPersonas = useCallback(
    async (target: string, opts: { force?: boolean; silent?: boolean } = {}): Promise<void> => {
      const id = ++reqId.current
      if (!target) {
        setPersonas(null)
        setSelectedKey('')
        setPersonaLoading(null)
        setPersonaError('')
        return
      }
      if (!opts.silent) setPersonaLoading(opts.force ? 'refresh' : 'load')
      try {
        const p = checkedPersonas(
          await api<StylePersonasPayload>('/api/style-personas?chat=' + encodeURIComponent(target)),
          target,
        )
        if (id !== reqId.current || chatRef.current !== target) return
        setPersonas(p)
        setPersonaError('')
        setSelectedKey((prev) => {
          const top = p.top10 ?? []
          if (prev && top.some((x) => x.person_key === prev)) return prev
          return (
            top.find((x) => x.person_key === p.selected_person_key)?.person_key || top[0]?.person_key || ''
          )
        })
      } catch (e) {
        if (id !== reqId.current) return
        setPersonaError(errMsg(e))
        if (!opts.silent) notifyRef.current(`读取人格库失败：${errMsg(e)}`, true)
      } finally {
        if (id === reqId.current) setPersonaLoading(null)
      }
    },
    [],
  )

  const boot = useCallback(async (): Promise<void> => {
    const id = ++reqId.current
    setBooting(true)
    setPersonas(null)
    setPersonaLoading(null)
    setSelectedKey('')
    setOutput(null)
    setTestMessage('')
    setTestReply('')
    const [s, c] = await Promise.allSettled([
      api<StatusLite>('/api/status-lite'),
      api<ChatsResp>('/api/chats'),
    ])
    if (id !== reqId.current) return
    const cfg = s.status === 'fulfilled' ? s.value?.config : undefined
    if (cfg?.agent) {
      applyConfig(cfg)
      setBootError('')
    } else {
      setBootError(s.status === 'rejected' ? errMsg(s.reason) : '缺少助手配置，已暂停编辑')
    }
    const rows = c.status === 'fulfilled' && Array.isArray(c.value?.chats) ? c.value.chats : []
    const groups = rows.filter(
      (row) =>
        typeof row?.username === 'string' &&
        row.username &&
        (row.is_group === 1 ||
          row.is_group === true ||
          (row.is_group == null && row.username.endsWith('@chatroom'))),
    )
    setChats(groups)
    setChatError(c.status === 'rejected' ? errMsg(c.reason) : '')
    const selected = cfg?.style_personas?.selected_by_chat as Json | undefined
    const target =
      groups.find((row) => row.username === chatRef.current)?.username ||
      groups.find((row) => selected?.[row.username])?.username ||
      groups[0]?.username ||
      ''
    chatRef.current = target
    setChat(target)
    setBooting(false)
    void loadPersonas(target)
  }, [applyConfig, loadPersonas])

  useEffect(() => {
    void boot()
    return () => {
      reqId.current++
    }
  }, [boot])

  const running = personas?.build_state?.running === true
  useEffect(() => {
    if (!chat || booting || (!running && busy !== 'rebuild')) return
    let disposed = false
    let timer: number
    const tick = async () => {
      if (disposed || chatRef.current !== chat) return
      if (!document.hidden) await loadPersonas(chat, { silent: true })
      if (!disposed) timer = window.setTimeout(tick, 4000)
    }
    timer = window.setTimeout(tick, 4000)
    return () => {
      disposed = true
      window.clearTimeout(timer)
    }
  }, [running, busy, chat, booting, loadPersonas])

  const agentDirty = config !== null && JSON.stringify(form) !== agentBase
  const styleDirty = config !== null && JSON.stringify(draft.values) !== styleBase
  const dirty = agentDirty || styleDirty

  const aliasList = useMemo(() => parseAliases(form.aliases), [form.aliases])

  const chatOptions = useMemo((): ChatItem[] => {
    const q = chatFilter.trim().toLowerCase()
    let list = chats
    if (q) {
      list = list.filter(
        (c) => (c.display_name ?? '').toLowerCase().includes(q) || c.username.toLowerCase().includes(q),
      )
    }
    list = list.slice(0, 400)
    if (chat && !list.some((c) => c.username === chat)) {
      const found = chats.find((c) => c.username === chat)
      if (!found) return list
      list = [found, ...list]
    }
    return list
  }, [chats, chatFilter, chat])

  const top10 = personas?.top10 ?? []
  const enabledKey = personas?.selected_person_key ?? ''
  const personaEnabled =
    !!enabledKey &&
    config?.agent?.style_rewrite_enabled !== false &&
    config?.style_personas?.enabled === true &&
    config.style_personas.rewrite_enabled === true
  const selectedPerson = top10.find((p) => p.person_key === selectedKey) ?? null
  const record = selectedPerson && personas?.cards?.[selectedPerson.person_key]
  const selectedCard =
    record &&
    (!record.chat_username || record.chat_username === chat) &&
    (!record.person_key || record.person_key === selectedKey) &&
    record.card &&
    typeof record.card === 'object' &&
    !Array.isArray(record.card)
      ? (record.card as Json)
      : null
  const chatName =
    personas?.chat_display_name ||
    chats.find((c) => c.username === chat)?.display_name ||
    (chat ? chat : '当前群')
  const build = personas?.build_state ?? {}
  const buildPct = build.total ? Math.round((Number(build.done ?? 0) / Number(build.total || 1)) * 100) : 0
  const locked = booting || saving || busy !== null
  const actionsLocked = locked || personaLoading !== null || !chat || !config || !!bootError || !!personaError
  const canBuild = top10.some((p) => p.sample_status === 'ok')

  const setField = <K extends keyof AgentForm>(key: K, value: AgentForm[K]): void => {
    setForm((prev) => ({ ...prev, [key]: value }))
  }

  const onFormText =
    (key: 'name' | 'aliases' | 'personality' | 'safety') =>
    (e: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>): void => {
      setField(key, e.target.value)
    }

  const setStyleValue = (key: string, value: string | boolean): void => {
    setDraft((prev) => ({ ...prev, values: { ...prev.values, [key]: value } }))
  }

  const handleSave = async (e: FormEvent<HTMLFormElement>): Promise<void> => {
    e.preventDefault()
    if (!config || locked || bootError || !dirty) return
    const original = agentToForm(config.agent)
    const agent: AgentConfig = {}
    if (form.name !== original.name) {
      if (!form.name.trim()) {
        setSection('基础人格')
        return notify('助手名称不能为空', true)
      }
      agent.name = form.name.trim()
    }
    if (form.aliases !== original.aliases) {
      if (aliasList.length > 30) {
        setSection('基础人格')
        return notify('别名最多可设置 30 个', true)
      }
      agent.aliases = aliasList
    }
    if (form.safety !== original.safety) agent.safety_policy = form.safety
    if (form.personality !== original.personality) agent.personality = form.personality
    if (form.enabled !== original.enabled) agent.enabled = form.enabled
    if (form.style_rewrite_enabled !== original.style_rewrite_enabled) {
      agent.style_rewrite_enabled = form.style_rewrite_enabled
    }

    const stylePatch: Json = {}
    const base = styleToDraft(config.style_personas)
    for (const key of draft.order) {
      const v = draft.values[key]
      if (v === base.values[key]) continue
      if (draft.kinds[key] === 'num') {
        const [min, max] = STYLE_RANGES[key]
        const n = Number(v)
        if (
          v === '' ||
          !Number.isFinite(n) ||
          n < min ||
          n > max ||
          (key !== 'strength' && !Number.isInteger(n))
        ) {
          setSection('风格设置')
          return notify(`请填写${min} 至 ${max} 之间的${STYLE_LABELS[key]}`, true)
        }
        stylePatch[key] = n
      } else {
        stylePatch[key] = v === true
      }
    }

    if (!window.confirm('保存已修改的人格偏好？这些设置将应用于所有使用全局偏好的群聊。')) return
    setSaving(true)
    try {
      const saved = await api<StatusLite>('/api/config', {
        _save_source: 'persona',
        ...(Object.keys(agent).length ? { agent } : {}),
        ...(Object.keys(stylePatch).length ? { style_personas: stylePatch } : {}),
      })
      const cfg = saved.config?.agent ? saved.config : (await api<StatusLite>('/api/status-lite')).config
      if (!cfg?.agent) throw new Error('服务未返回配置，请刷新核对保存结果')
      applyConfig(cfg)
      notify('人格偏好已保存')
      if (chat && (styleDirty || agent.aliases || agent.name)) await loadPersonas(chat, { force: true })
    } catch (err) {
      notify(`保存失败：${errMsg(err)}`, true)
    } finally {
      setSaving(false)
    }
  }

  const handleReset = (): void => {
    if (!config || !dirty) return
    if (!window.confirm('确定放弃所有未保存的修改吗？')) return
    applyConfig(config)
    notify('已恢复为已保存的配置')
  }

  const handleReloadAll = (): void => {
    if (dirty && !window.confirm('有未保存的修改，重新加载会丢弃这些修改，继续吗？')) return
    void boot()
  }

  const onChatChange = (e: ChangeEvent<HTMLSelectElement>): void => {
    const v = e.target.value
    if (locked || !chats.some((row) => row.username === v)) return
    chatRef.current = v
    setPersonas(null)
    setPersonaError('')
    setTestMessage('')
    setTestReply('')
    setChat(v)
    setSelectedKey('')
    setOutput(null)
    void loadPersonas(v)
  }

  const onChatFilter = (e: ChangeEvent<HTMLInputElement>): void => setChatFilter(e.target.value)

  const handleRefresh = (): void => {
    if (!chatRef.current) return handleReloadAll()
    void loadPersonas(chatRef.current, { force: true })
  }

  const handleRebuild = async (): Promise<void> => {
    if (actionsLocked || running || !canBuild) return
    const warn = dirty ? '\n\n尚未保存的设置不会用于本次构建。' : ''
    if (
      !window.confirm(
        `重新构建「${chatName}」的人格库？\n\n系统会将符合条件的群聊样本提交给配置的模型，可能产生费用，并覆盖相应人格卡。${warn}`,
      )
    ) {
      return
    }
    setBusy('rebuild')
    setOutput({ kind: 'info', text: '正在批量构建 Top10 人格，请稍候…' })
    try {
      const r = await api<RebuildResp>('/api/style-personas/rebuild', {
        chat_username: chat,
        force: true,
      })
      const ok = (r.results ?? []).filter((x) => x.ok).length
      const failures = r.failures ?? []
      setOutput({ kind: 'rebuild', ok, failures })
      notify(`Top10 构建完成：成功 ${ok}，失败 ${failures.length}`, failures.length > 0 && ok === 0)
      await loadPersonas(chatRef.current, { force: true })
    } catch (err) {
      const message = `未能确认构建结果，请先核对进度再决定是否重试。${errMsg(err)}`
      setOutput({ kind: 'error', text: message })
      notify(message, true)
      await loadPersonas(chatRef.current, { force: true })
    } finally {
      setBusy(null)
    }
  }

  const selectForChat = async (key: string): Promise<void> => {
    if (actionsLocked || running || (key ? !selectedCard || key !== selectedKey : !enabledKey)) return
    const name = selectedPerson?.display_name || key
    const prompt = key
      ? `将「${name}」设为「${chatName}」的群人格？\n\n仅保存本群选择。应用改写需要同时开启风格改写、群人格库及按已选人格改写。`
      : `取消「${chatName}」的群人格选择？其他群的选择和全局开关将保留。`
    if (!window.confirm(prompt)) return
    setBusy(key ? 'select' : 'disable')
    try {
      const result = checkedPersonas(
        await api<StylePersonasPayload>('/api/style-personas/select', {
          chat_username: chat,
          person_key: key,
          workspace_only: true,
          expected_person_key: enabledKey,
        }),
        chat,
      )
      if (result.selected_person_key !== key) throw new Error('服务未确认群人格，请刷新后核对')
      setPersonas(result)
      const persisted = result.settings
      if (persisted) {
        // Keep unsaved preference edits separate from immediate group actions.
        if (styleDirty) {
          setConfig(
            (prev) =>
              prev && {
                ...prev,
                style_personas: {
                  ...prev.style_personas,
                  selected_by_chat: persisted.selected_by_chat,
                },
              },
          )
        } else {
          const d = styleToDraft(persisted)
          setConfig((prev) => prev && { ...prev, style_personas: persisted })
          setDraft(d)
          setStyleBase(JSON.stringify(d.values))
        }
      }
      const message = key ? `已为「${chatName}」选择「${name}」` : `已清除「${chatName}」的群人格选择`
      setOutput({ kind: 'info', text: message })
      notify(message)
    } catch (err) {
      setOutput({ kind: 'error', text: errMsg(err) })
      notify(errMsg(err), true)
    } finally {
      setBusy(null)
    }
  }

  const handleEvidence = async (): Promise<void> => {
    if (actionsLocked || running || !selectedPerson) {
      notify('请先选择一个人格', true)
      return
    }
    setBusy('evidence')
    setOutput({ kind: 'info', text: '正在检索这个人的历史原话…' })
    try {
      const r = await api<EvidenceResp>('/api/style-personas/evidence', {
        chat_username: chat,
        person_key: selectedKey,
        message: testMessage,
        reply: testReply,
        limit: 8,
      })
      setOutput({ kind: 'evidence', items: Array.isArray(r.evidence) ? r.evidence : [] })
    } catch (err) {
      setOutput({ kind: 'error', text: `检索失败：${errMsg(err)}` })
    } finally {
      setBusy(null)
    }
  }

  const handleRewrite = async (): Promise<void> => {
    if (actionsLocked || running || !selectedCard) {
      notify('请先选择一个人格', true)
      return
    }
    if (!testReply.trim()) {
      notify('请先填写待改写的回复', true)
      return
    }
    setBusy('rewrite')
    setOutput({ kind: 'info', text: '正在调用 LLM 改写…' })
    try {
      const r = await api<RewriteResp>('/api/style-personas/test-rewrite', {
        chat_username: chat,
        person_key: selectedKey,
        message: testMessage,
        text: testReply,
      })
      setOutput({ kind: 'rewrite', data: r })
    } catch (err) {
      setOutput({ kind: 'error', text: `改写失败：${errMsg(err)}` })
    } finally {
      setBusy(null)
    }
  }

  const handleCopy = (text: string): void => {
    if (!navigator.clipboard) {
      notify('当前环境不支持剪贴板', true)
      return
    }
    navigator.clipboard.writeText(text).then(
      () => notify('已复制到剪贴板'),
      (err: unknown) => notify(`复制失败：${errMsg(err)}`, true),
    )
  }

  const onTestMessage = (e: ChangeEvent<HTMLTextAreaElement>): void => setTestMessage(e.target.value)
  const onTestReply = (e: ChangeEvent<HTMLTextAreaElement>): void => setTestReply(e.target.value)

  const qualityEntries = selectedPerson?.quality_score
    ? Object.entries(selectedPerson.quality_score).filter(
        ([k, v]) => Object.hasOwn(QUALITY_MAX, k) && typeof v === 'number',
      )
    : []

  const spin = (on: boolean, Icon: typeof Search, size = 15): ReactNode =>
    on ? <Loader2 size={size} className="pp-spin" /> : <Icon size={size} />

  return (
    <div className="panel-Persona">
      {bootError && (
        <div className="pp-alert" role="alert">
          <AlertTriangle size={16} />
          <span>配置读取失败：{bootError}</span>
          <button
            type="button"
            className="btn pp-btn-ghost pp-btn-xs"
            disabled={locked}
            onClick={handleReloadAll}
          >
            <RefreshCw size={13} />
            重试
          </button>
        </div>
      )}

      <div className="pp-picker" role="group" aria-label="人格设置分区">
        {(['基础人格', '风格设置', '群人格库'] as const).map((part) => (
          <button
            type="button"
            key={part}
            aria-pressed={section === part}
            onClick={() => setSection(part)}
            disabled={saving}
          >
            {part}
            {((part === '基础人格' && agentDirty) || (part === '风格设置' && styleDirty)) && (
              <i aria-hidden className="pp-dot" title="尚未保存" />
            )}
          </button>
        ))}
      </div>
      <div className="pp-grid">
        {section !== '群人格库' && (
          <form
            className="panel pp-card pp-agent"
            onSubmit={(e: FormEvent<HTMLFormElement>) => void handleSave(e)}
          >
            <header className="pp-head">
              <span className="pp-ico">
                <Bot size={18} />
              </span>
              <div className="pp-head-text">
                <h2>{section === '基础人格' ? '助手怎么说话' : '风格改写'}</h2>
                <p>
                  {section === '基础人格'
                    ? '先设置名字和性格，未单独设置人格的群会沿用。'
                    : '选择群人格后，按该成员的说话习惯调整回复。'}
                </p>
              </div>
              <button
                type="button"
                className="btn pp-btn-ghost pp-btn-icon"
                onClick={handleReloadAll}
                disabled={locked}
                title="重新加载配置"
                aria-label="重新加载配置"
              >
                {spin(booting, RefreshCw)}
              </button>
            </header>

            {booting && !config ? (
              <div className="pp-skeleton">
                <span />
                <span />
                <span className="tall" />
                <span className="tall" />
              </div>
            ) : (
              <fieldset className="pp-fields" disabled={!config || !!bootError || locked}>
                {section === '基础人格' ? (
                  <div className="pp-basics">
                    <div className="pp-toggles">
                      <Toggle
                        checked={form.enabled}
                        onChange={(v) => setField('enabled', v)}
                        label="启用助手"
                        hint="影响全部自动接话规则"
                      />
                      <Toggle
                        checked={form.style_rewrite_enabled}
                        onChange={(v) => setField('style_rewrite_enabled', v)}
                        label="风格改写"
                        hint="搭配群人格库使用"
                      />
                    </div>

                    <Field label="助手名称" icon={<UserRound size={14} />}>
                      <input
                        type="text"
                        value={form.name}
                        onChange={onFormText('name')}
                        placeholder="例如：小助手"
                        maxLength={40}
                      />
                    </Field>

                    <Field
                      label="别名 / 唤醒词"
                      icon={<Tags size={14} />}
                      hint={
                        aliasList.length > 0 ? (
                          <span className="pp-chips">
                            {aliasList.map((a) => (
                              <span key={a} className="pp-chip pp-chip-green">
                                {a}
                              </span>
                            ))}
                          </span>
                        ) : (
                          '用逗号或顿号分隔，最多 30 个'
                        )
                      }
                    >
                      <input
                        type="text"
                        value={form.aliases}
                        onChange={onFormText('aliases')}
                        placeholder="小助，助手，阿助"
                      />
                    </Field>

                    <Field label="性格设定" icon={<Sparkles size={14} />}>
                      <textarea
                        rows={4}
                        value={form.personality}
                        onChange={onFormText('personality')}
                        placeholder="描述说话风格、语气、兴趣与表达习惯…"
                      />
                    </Field>

                    <Field
                      label="安全规则"
                      icon={<ShieldCheck size={14} />}
                      hint="隐私信息、敏感话题与回复边界"
                    >
                      <textarea
                        rows={4}
                        value={form.safety}
                        onChange={onFormText('safety')}
                        placeholder="例如：不透露隐私，不参与争吵，不承诺金钱相关事项…"
                      />
                    </Field>
                  </div>
                ) : (
                  <>
                    {!form.style_rewrite_enabled && (
                      <p className="pp-managed">风格改写总开关已关闭，可在「基础人格」中开启。</p>
                    )}
                    <div className="pp-style-fields">
                      {draft.order.map((key) => {
                        const kind = draft.kinds[key]
                        const v = draft.values[key]
                        const label = STYLE_LABELS[key] ?? key
                        if (kind === 'bool') {
                          return (
                            <Toggle
                              key={key}
                              checked={v === true}
                              onChange={(val) => setStyleValue(key, val)}
                              label={label}
                              hint={key === 'enabled' ? '全局开关，选择人格后才会生效' : undefined}
                            />
                          )
                        }
                        const [min, max] = STYLE_RANGES[key]
                        return (
                          <Field key={key} label={label} hint={`范围 ${min}–${max}`}>
                            <input
                              type="number"
                              min={min}
                              max={max}
                              step={key === 'strength' ? 'any' : 1}
                              inputMode="decimal"
                              value={typeof v === 'string' ? v : ''}
                              onChange={(e: ChangeEvent<HTMLInputElement>) =>
                                setStyleValue(key, e.target.value)
                              }
                            />
                          </Field>
                        )
                      })}
                    </div>

                    <div className="pp-managed">
                      {draft.order.length
                        ? '群人格选择单独保存，偏好设置对所有群生效。'
                        : '当前服务未提供人格库设置。'}
                    </div>
                  </>
                )}
              </fieldset>
            )}

            <footer className="pp-actions">
              <span className={`pp-state ${dirty ? 'is-dirty' : ''}`}>
                {booting ? (
                  '正在加载'
                ) : bootError ? (
                  '配置不可用'
                ) : dirty ? (
                  <>
                    <span className="pp-dot" />
                    {agentDirty && styleDirty ? '两项偏好待保存' : '有未保存修改'}
                  </>
                ) : (
                  <>
                    <CheckCircle2 size={14} />
                    已同步
                  </>
                )}
              </span>
              <button
                type="button"
                className="btn pp-btn-ghost"
                onClick={handleReset}
                disabled={!dirty || locked}
              >
                <RotateCcw size={15} />
                还原
              </button>
              <button
                type="submit"
                className="btn pp-btn-primary"
                disabled={!config || !dirty || locked || !!bootError}
              >
                {spin(saving, Save)}
                {saving ? '保存中' : '保存'}
              </button>
            </footer>
          </form>
        )}
        {section === '群人格库' && (
          <section className="panel pp-card pp-lab">
            <header className="pp-head">
              <span className="pp-ico">
                <Users size={18} />
              </span>
              <div className="pp-head-text">
                <h2>群人格 Top10</h2>
                <p>
                  基于归档消息学习高频成员的说话风格。查看全部群成员请到 <a href="#groups">群组与成员</a>。
                </p>
              </div>
            </header>

            <div className="pp-chatbar">
              <div className="pp-chat-search">
                <Search size={14} />
                <input
                  type="search"
                  value={chatFilter}
                  onChange={onChatFilter}
                  placeholder="筛选群聊"
                  aria-label="筛选群聊"
                />
              </div>
              <select
                value={chat}
                onChange={onChatChange}
                aria-label="选择群聊"
                disabled={locked || !chats.length}
              >
                {!chat && <option value="">{booting ? '正在读取群聊' : '暂无已同步群聊'}</option>}
                {chatOptions.map((c) => (
                  <option key={c.username} value={c.username}>
                    {c.display_name || c.username}
                  </option>
                ))}
              </select>
              <div className="pp-chat-actions">
                <button
                  type="button"
                  className="btn pp-btn-ghost"
                  onClick={handleRefresh}
                  disabled={locked || !!personaLoading}
                >
                  {spin(personaLoading !== null, RefreshCw)}
                  刷新
                </button>
                <button
                  type="button"
                  className="btn pp-btn-warn"
                  onClick={() => void handleRebuild()}
                  disabled={actionsLocked || running || !canBuild}
                  title={canBuild ? '将符合条件的样本提交给当前配置的模型' : '暂无达到样本门槛的群成员'}
                >
                  {spin(busy === 'rebuild', Hammer)}
                  {busy === 'rebuild' ? '重建中' : '批量构建 Top10'}
                </button>
              </div>
            </div>

            {booting ? (
              <div className="pp-status is-loading">正在读取群聊</div>
            ) : !chat ? (
              <div className={`pp-status ${chatError ? 'is-bad' : ''}`}>
                <strong>{chatError ? '群聊列表读取失败' : '暂无可用群聊'}</strong>
                <em>{chatError || '需先同步群聊历史消息。仅有群名单时无法学习说话风格。'}</em>
              </div>
            ) : running ? (
              <div className="pp-status is-loading">
                <span className="pp-status-tag">构建中</span>
                <strong>
                  {build.current || 'Top10 人格'} · {fmt(build.done ?? 0)} / {fmt(build.total ?? 0)}
                </strong>
                <em>{buildPct}%</em>
                <div className="pp-progress">
                  <span style={{ width: `${buildPct}%` }} />
                </div>
              </div>
            ) : personaError ? (
              <div className="pp-status is-bad">
                <span className="pp-status-tag">失败</span>
                <strong>人格库读取失败</strong>
                <em title={personaError}>{personaError}</em>
              </div>
            ) : personaLoading && !personas ? (
              <div className="pp-status is-loading">
                <span className="pp-status-tag">加载中</span>
                <strong>正在读取当前群 Top10 人格库</strong>
              </div>
            ) : (
              <div className={`pp-status ${personaEnabled ? 'is-on' : ''}`}>
                <span className="pp-status-tag">{personaEnabled ? '已开启改写' : '未开启改写'}</span>
                <strong>
                  {chatName} ·{' '}
                  {enabledKey
                    ? `当前人格 ${top10.find((p) => p.person_key === enabledKey)?.display_name || enabledKey}`
                    : '未选择人格'}
                </strong>
                {enabledKey && !top10.some((p) => p.person_key === enabledKey) ? (
                  <button
                    type="button"
                    className="btn pp-btn-danger"
                    onClick={() => void selectForChat('')}
                    disabled={actionsLocked}
                  >
                    取消本群选择
                  </button>
                ) : (
                  <em>Top10 {fmt(top10.length)}</em>
                )}
              </div>
            )}

            {chat && !personaError && !booting && (
              <>
                <div className="pp-split">
                  <div className="pp-list" role="list">
                    {personaLoading && !personas ? (
                      Array.from({ length: 4 }, (_, i) => <div key={i} className="pp-person-skel" />)
                    ) : top10.length === 0 ? (
                      <div className="pp-empty">
                        <Users size={22} />
                        <p>当前群还没有可用 Top10 成员。</p>
                        <span>请先同步本群的历史消息。</span>
                      </div>
                    ) : (
                      top10.map((person) => {
                        const active = person.person_key === selectedKey
                        const enabled = person.person_key === enabledKey
                        const weak = person.sample_status !== undefined && person.sample_status !== 'ok'
                        const name = person.display_name || person.person_key
                        return (
                          <button
                            key={person.person_key}
                            type="button"
                            role="listitem"
                            aria-pressed={active}
                            className={`pp-person${active ? ' is-active' : ''}${enabled ? ' is-enabled' : ''}${weak ? ' is-weak' : ''}`}
                            disabled={locked || !!personaLoading}
                            onClick={() => {
                              setSelectedKey(person.person_key)
                              setOutput(null)
                            }}
                          >
                            <span className="pp-rank">#{person.rank ?? '-'}</span>
                            <Avatar key={person.avatar_url ?? 'none'} name={name} url={person.avatar_url} />
                            <span className="pp-person-info">
                              <strong>{name}</strong>
                              <em>
                                <span className={`pp-lv pp-lv-${levelClass(person.level)}`}>
                                  {person.level || 'D'}
                                </span>
                                {fmt(person.text_message_count || person.message_count || 0)} 样本
                              </em>
                            </span>
                            <span className={`pp-score${person.has_card ? '' : ' is-none'}`}>
                              {person.has_card ? `${fmt(person.quality_score?.total ?? 0)}分` : '未构建'}
                            </span>
                            {enabled && (
                              <span className="pp-enabled-mark" title="当前人格">
                                <CheckCircle2 size={13} />
                              </span>
                            )}
                          </button>
                        )
                      })
                    )}
                  </div>

                  <div className="pp-detail">
                    {selectedPerson ? (
                      <>
                        <div className="pp-detail-head">
                          <Avatar
                            key={selectedPerson.avatar_url ?? 'none'}
                            name={selectedPerson.display_name || selectedPerson.person_key}
                            url={selectedPerson.avatar_url}
                            size="lg"
                          />
                          <div className="pp-detail-title">
                            <strong>{selectedPerson.display_name || selectedPerson.person_key}</strong>
                            <span className="pp-detail-meta">
                              <span className={`pp-lv pp-lv-${levelClass(selectedPerson.level)}`}>
                                {selectedPerson.level || 'D'}
                              </span>
                              #{selectedPerson.rank ?? '-'} ·{' '}
                              {fmt(selectedPerson.text_message_count || selectedPerson.message_count || 0)}{' '}
                              样本
                              {selectedPerson.sample_status && selectedPerson.sample_status !== 'ok' && (
                                <span className="pp-tag-warn">样本不足</span>
                              )}
                              {selectedPerson.person_key === enabledKey && personaEnabled && (
                                <span className="pp-tag-on">使用中</span>
                              )}
                            </span>
                          </div>
                          {selectedPerson.has_card && (
                            <div className="pp-total" title="质量总分">
                              <strong>{fmt(selectedPerson.quality_score?.total ?? 0)}</strong>
                              <span>质量分</span>
                            </div>
                          )}
                        </div>

                        {qualityEntries.length > 0 && (
                          <div className="pp-quality">
                            {qualityEntries.map(([k, v]) => (
                              <div key={k} className="pp-q-row">
                                <span>{QUALITY_LABELS[k] ?? k}</span>
                                <div className="pp-q-track">
                                  <span
                                    style={{ width: `${clampPct((Number(v) * 100) / QUALITY_MAX[k])}%` }}
                                  />
                                </div>
                                <em>
                                  {fmt(v)}/{QUALITY_MAX[k]}
                                </em>
                              </div>
                            ))}
                          </div>
                        )}

                        <div className="pp-detail-actions">
                          {selectedPerson.person_key === enabledKey ? (
                            <button
                              type="button"
                              className="btn pp-btn-danger"
                              onClick={() => void selectForChat('')}
                              disabled={actionsLocked || running}
                            >
                              {spin(busy === 'disable', PowerOff)}
                              取消本群选择
                            </button>
                          ) : (
                            <button
                              type="button"
                              className="btn pp-btn-primary"
                              onClick={() => void selectForChat(selectedKey)}
                              disabled={actionsLocked || running || !selectedCard}
                              title={selectedCard ? undefined : '请先构建人格卡'}
                            >
                              {spin(busy === 'select', Power)}
                              设为本群人格
                            </button>
                          )}
                        </div>

                        {selectedCard ? (
                          <CardView card={selectedCard} />
                        ) : (
                          <div className="pp-empty-mini">该成员尚未生成人格卡，请先批量构建。</div>
                        )}
                      </>
                    ) : (
                      <div className="pp-empty">
                        <UserRound size={22} />
                        <p>选择成员查看人格卡</p>
                      </div>
                    )}
                  </div>
                </div>

                <div className="pp-test">
                  <div className="pp-subhead">
                    <Wand2 size={14} />
                    <span>贴脸改写测试</span>
                    <em className="pp-muted-badge">改写会调用模型，不会发送微信消息</em>
                  </div>
                  <div className="pp-test-grid">
                    <Field label="对方消息（可选）" icon={<MessageSquareQuote size={14} />}>
                      <textarea
                        rows={2}
                        value={testMessage}
                        disabled={locked || !selectedPerson}
                        maxLength={1000}
                        onChange={onTestMessage}
                        placeholder="例如：周末一起去爬山吗？"
                      />
                    </Field>
                    <Field label="待改写回复" icon={<Sparkles size={14} />}>
                      <textarea
                        rows={2}
                        value={testReply}
                        disabled={locked || !selectedPerson}
                        maxLength={1000}
                        onChange={onTestReply}
                        placeholder="例如：好的，我周六有空。"
                      />
                    </Field>
                  </div>
                  <div className="pp-test-actions">
                    {dirty && <span className="pp-hint">全局偏好有未保存修改，测试使用已保存的配置</span>}
                    <button
                      type="button"
                      className="btn pp-btn-ghost"
                      onClick={() => void handleEvidence()}
                      disabled={!selectedPerson || actionsLocked || running}
                    >
                      {spin(busy === 'evidence', Search)}
                      {busy === 'evidence' ? '检索中' : '检索原话'}
                    </button>
                    <button
                      type="button"
                      className="btn pp-btn-primary"
                      onClick={() => void handleRewrite()}
                      disabled={!selectedCard || actionsLocked || running || !testReply.trim()}
                    >
                      {spin(busy === 'rewrite', Wand2)}
                      {busy === 'rewrite' ? '改写中' : '测试贴脸改写'}
                    </button>
                  </div>
                  {output && (
                    <div className="pp-output" aria-live="polite">
                      <OutputView output={output} onCopy={handleCopy} />
                    </div>
                  )}
                </div>
              </>
            )}
          </section>
        )}
      </div>
    </div>
  )
}
