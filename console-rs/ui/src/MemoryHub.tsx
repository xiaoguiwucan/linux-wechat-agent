import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type KeyboardEvent,
  type ReactNode,
} from 'react'
import {
  AlertTriangle,
  BookOpen,
  Brain,
  CheckCircle2,
  Clock,
  Eye,
  EyeOff,
  Layers,
  Lightbulb,
  Loader2,
  MessageSquareQuote,
  Network,
  Power,
  PowerOff,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  Settings2,
  Sparkles,
  Tag,
  Trash2,
  Users,
  X,
} from 'lucide-react'
import { api, pageData, type Notify } from './api'
import { useMemoryGroups } from './useMemoryGroups'
import './MemoryHub.css'

type Dict = Record<string, unknown>
type Id = string | number
type Tab = 'people' | 'facts' | 'stories' | 'graph' | 'layers'
type ReviewKind = 'person' | 'fact'
type ReviewAction = 'update' | 'activate' | 'disable' | 'delete'
type StoryTone = 'summary' | 'fact' | 'person'
type DraftValue = string | boolean

type ReviewFn = (
  kind: ReviewKind,
  id: string,
  action: ReviewAction,
  fields: Dict,
  label: string,
) => Promise<void>

interface BaseItem {
  item_id?: Id
  id?: Id
  status?: string
  updated_at?: string
  reviewed_at?: string
  review_note?: string
  confidence?: number | string
  [key: string]: unknown
}

interface Person extends BaseItem {
  profile_id?: Id
  person_key?: string
  display_name?: string
  message_count?: number
  derived?: { message_count?: number }
  latest_time?: number | string
  inferred?: boolean
  traits?: unknown
  preferences?: unknown
  storyline?: unknown[]
  recent_snippets?: unknown[]
  evidence?: unknown[]
  tags?: unknown
  summary?: string
  profile_summary?: string
}

interface Fact extends BaseItem {
  fact_id?: Id
  subject?: string
  predicate?: string
  object?: string
  category?: string
  source_messages?: unknown[]
  source_message_uids?: unknown[]
  first_seen_time?: number | string
  last_seen_time?: number | string
}

interface Summary extends BaseItem {
  summary_id?: Id
  chat_username?: string
  chat_display_name?: string
  summary?: string
  topics?: unknown[]
  message_count?: number
  end_time?: number | string
}

interface Edge extends BaseItem {
  edge_id?: Id
  source_node?: string
  relation?: string
  target_node?: string
  weight?: number
}

interface ExtractionRun {
  ok?: boolean
  started_at?: string
  finished_at?: string | null
  chat_username?: string
  message_count?: number
  facts_count?: number
  people_count?: number
  error?: string
}

interface Semantic {
  people?: Person[]
  facts?: Fact[]
  summaries?: Summary[]
  edges?: Edge[]
  totals?: { people?: number; facts?: number; summaries?: number; edges?: number }
}

interface Story {
  key: string
  time: number
  title: string
  text: string
  tags: string[]
  meta: string
  tone: StoryTone
}

interface Point {
  x: number
  y: number
}

const TONES = ['green', 'amber', 'teal', 'rose', 'slate'] as const
type Tone = (typeof TONES)[number]

const CATEGORY_LABELS: Record<string, string> = {
  preference: '偏好',
  plan: '计划',
  event: '事件',
  relationship: '关系',
  relation: '关系',
  identity: '身份',
  habit: '习惯',
  work: '工作',
  job: '工作',
  location: '地点',
  schedule: '日程',
  interest: '兴趣',
  health: '健康',
  family: '家庭',
  other: '其他',
}

const limits: Record<string, [string, number, number]> = {
  interval_seconds: ['检查间隔（秒）', 5, 86400],
  min_new_messages: ['新增消息达到（条）', 1, 500],
  limit: ['每次最多读取（条）', 1, 500],
  batch_size: ['每批处理（条）', 1, 10],
}

const STORY_TONE_LABEL: Record<'all' | StoryTone, string> = {
  all: '全部',
  summary: '摘要',
  fact: '事实',
  person: '人物',
}

const isObj = (v: unknown): v is Dict => typeof v === 'object' && v !== null && !Array.isArray(v)

function str(v: unknown): string {
  if (v === null || v === undefined) return ''
  if (typeof v === 'string') return v
  if (typeof v === 'number' || typeof v === 'boolean') return String(v)
  try {
    return JSON.stringify(v)
  } catch {
    return ''
  }
}

function num(v: unknown): number {
  const n = Number(v)
  return Number.isFinite(n) ? n : 0
}

const fmtNum = (n: number): string => n.toLocaleString('zh-CN')
const errMsg = (e: unknown): string => (e instanceof Error ? e.message : str(e) || '未知错误')
const uniq = (list: string[]): string[] => Array.from(new Set(list.map((s) => s.trim()).filter(Boolean)))
const pad = (n: number): string => String(n).padStart(2, '0')

function trunc(s: string, n: number): string {
  const chars = Array.from(s)
  return chars.length > n ? `${chars.slice(0, n).join('')}…` : s
}

function toMs(v: unknown): number {
  if (v === null || v === undefined || v === '') return 0
  const n = typeof v === 'number' ? v : Number(v)
  if (Number.isFinite(n) && n > 0) return n > 1e12 ? n : n * 1000
  const p = Date.parse(str(v))
  return Number.isFinite(p) ? p : 0
}

function fmtTime(v: unknown): string {
  const ms = toMs(v)
  if (!ms) return ''
  const d = new Date(ms)
  const md = `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`
  return d.getFullYear() === new Date().getFullYear() ? md : `${d.getFullYear()}-${md}`
}

function relTime(ms: number): string {
  if (!ms) return '--'
  const diff = Date.now() - ms
  if (diff < 60_000) return '刚刚'
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`
  if (diff < 86_400_000) return `${Math.floor(diff / 3_600_000)} 小时前`
  if (diff < 30 * 86_400_000) return `${Math.floor(diff / 86_400_000)} 天前`
  return fmtTime(ms)
}

function confRatio(c: unknown): number {
  const n = num(c)
  return n > 1 ? n / 100 : n
}

function fmtConf(c: unknown): string {
  if (c === undefined || c === null || c === '') return '--'
  return `${Math.round(confRatio(c) * 100)}%`
}

function confLabel(c: unknown): string {
  const r = confRatio(c)
  return r >= 0.8 ? '高置信' : r >= 0.5 ? '中置信' : '低置信'
}

function statusText(s: unknown): string {
  return s === 'disabled' ? '已禁用' : s === 'deleted' ? '已删除' : '启用中'
}

function itemId(item: BaseItem, fallback = ''): string {
  const v = item.profile_id ?? item.fact_id ?? item.summary_id ?? item.edge_id ?? item.item_id ?? item.id
  return v === undefined || v === null || v === '' ? fallback : str(v)
}

function toneOf(key: string): Tone {
  let h = 0
  for (const ch of key) h = (h * 31 + ch.charCodeAt(0)) >>> 0
  return TONES[h % TONES.length] ?? 'green'
}

const catLabel = (k: string): string => CATEGORY_LABELS[k.toLowerCase()] ?? k

function nodeLabel(v: unknown): string {
  const s = str(v).trim()
  const i = s.indexOf(':')
  return i > 0 && i < 12 ? s.slice(i + 1) : s
}

const personName = (p: Person): string => p.display_name || p.person_key || '未知成员'
const personCount = (p: Person): number => num(p.message_count ?? p.derived?.message_count)
const initial = (s: string): string => Array.from(s.trim())[0] ?? '?'
const pid = (p: Person): string => itemId(p, `p:${p.person_key ?? p.display_name ?? ''}`)
const fid = (f: Fact): string => itemId(f, `f:${f.subject ?? ''}|${f.predicate ?? ''}|${f.object ?? ''}`)
const factText = (f: Fact): string => `${f.predicate ?? ''} ${f.object ?? ''}`.trim()
const personScore = (p: Person): number => personCount(p) + confRatio(p.confidence) * 100

function tagsOf(v: unknown): string[] {
  if (Array.isArray(v)) return v.map((x) => (isObj(x) ? str(x.label ?? x.name ?? x.value ?? x.tag) : str(x)))
  if (isObj(v)) {
    return Object.entries(v).flatMap(([k, val]) =>
      Array.isArray(val)
        ? val.map(str)
        : typeof val === 'string' && Array.from(val).length <= 14
          ? [val]
          : [k],
    )
  }
  if (typeof v === 'string') return v.split(/[,，、;；|]+/)
  return []
}

function personTags(p: Person): string[] {
  return uniq([...tagsOf(p.tags), ...tagsOf(p.traits), ...tagsOf(p.preferences)]).filter(
    (t) => Array.from(t).length <= 16,
  )
}

function personSummary(p: Person): string {
  const direct = str(p.summary ?? p.profile_summary ?? p.description ?? p.bio)
  if (direct) return direct
  const t = personTags(p).slice(0, 6)
  return t.length ? `关键词：${t.join('、')}` : '暂无画像摘要'
}

function quoteOf(x: unknown): { who: string; text: string; time: string } {
  if (isObj(x)) {
    const text = str(x.content ?? x.text ?? x.message ?? x.snippet ?? x.summary)
    return {
      who: str(x.sender_name ?? x.display_name ?? x.sender ?? x.speaker),
      text: text || str(x),
      time: fmtTime(x.create_time ?? x.time ?? x.timestamp),
    }
  }
  return { who: '', text: str(x), time: '' }
}

function visible<T extends BaseItem>(list: T[] | undefined, showDisabled: boolean): T[] {
  return (Array.isArray(list) ? list : []).filter(
    (x) => isObj(x) && x.status !== 'deleted' && (showDisabled || x.status !== 'disabled'),
  )
}

function extractSemantic(res: unknown): Semantic {
  if (!isObj(res)) return {}
  const s = res.semantic_memory ?? res.semantic ?? res.memory
  return (isObj(s) ? s : res) as Semantic
}

function revealOnNarrow(el: HTMLElement | null): void {
  if (!el || typeof window === 'undefined') return
  if (window.matchMedia('(max-width: 899px)').matches) {
    window.requestAnimationFrame(() => el.scrollIntoView({ behavior: 'smooth', block: 'start' }))
  }
}

function Chips({ items, tone = '', max = 8 }: { items: string[]; tone?: string; max?: number }) {
  const list = uniq(items).slice(0, max)
  if (!list.length) return null
  return (
    <div className="mh-chips">
      {list.map((t) => (
        <span key={t} className={`mh-chip ${tone}`}>
          {t}
        </span>
      ))}
    </div>
  )
}

function Empty({ text }: { text: string }) {
  return (
    <div className="mh-empty">
      <Sparkles size={18} />
      <span>{text}</span>
    </div>
  )
}

function Block({ title, icon, children }: { title: string; icon?: ReactNode; children: ReactNode }) {
  return (
    <section className="mh-block">
      <header className="mh-block-title">
        {icon}
        {title}
      </header>
      <div className="mh-block-body">{children}</div>
    </section>
  )
}

function KvGrid({ rows }: { rows: Array<[string, string]> }) {
  return (
    <dl className="mh-kv">
      {rows.map(([k, v]) => (
        <div key={k}>
          <dt>{k}</dt>
          <dd>{v || '--'}</dd>
        </div>
      ))}
    </dl>
  )
}

function ObjView({ value, tone }: { value: unknown; tone?: string }) {
  const empty =
    value === null ||
    value === undefined ||
    value === '' ||
    (Array.isArray(value) && value.length === 0) ||
    (isObj(value) && Object.keys(value).length === 0)
  if (empty) return <p className="mh-muted">暂无</p>
  if (Array.isArray(value)) return <Chips items={value.map(str)} tone={tone} max={16} />
  if (isObj(value)) {
    return (
      <dl className="mh-obj">
        {Object.entries(value).map(([k, v]) => (
          <div key={k}>
            <dt>{k}</dt>
            <dd>{Array.isArray(v) ? v.map(str).join('、') : str(v)}</dd>
          </div>
        ))}
      </dl>
    )
  }
  return <p>{str(value)}</p>
}

function Quotes({ items, max = 8 }: { items: unknown[]; max?: number }) {
  const list = items
    .slice(0, max)
    .map(quoteOf)
    .filter((q) => q.text)
  if (!list.length) return <p className="mh-muted">暂无证据片段</p>
  return (
    <ul className="mh-quotes">
      {list.map((q, i) => (
        <li key={`${i}-${q.text.slice(0, 12)}`}>
          <MessageSquareQuote size={14} />
          <div>
            {(q.who || q.time) && (
              <span className="mh-quote-meta">
                {q.who}
                {q.who && q.time ? ' · ' : ''}
                {q.time}
              </span>
            )}
            <p>{q.text}</p>
          </div>
        </li>
      ))}
    </ul>
  )
}

function StatusPill({ status }: { status?: string }) {
  const off = status === 'disabled'
  return <span className={`mh-pill ${off ? 'warn' : 'ok'}`}>{statusText(status)}</span>
}

function ReviewActions({
  kind,
  id,
  status,
  label,
  busy,
  onSave,
  onReview,
}: {
  kind: ReviewKind
  id: string
  status?: string
  label: string
  busy: string
  onSave: () => void
  onReview: ReviewFn
}) {
  const prefix = `${kind}:${id}:`
  const working = busy.startsWith(prefix)
  const spinning = (a: ReviewAction): boolean => busy === prefix + a
  const disabled = status === 'disabled'
  const toggle: ReviewAction = disabled ? 'activate' : 'disable'
  return (
    <div className="mh-actions">
      <button type="button" className="btn primary" disabled={working || !id} onClick={onSave}>
        {spinning('update') ? <Loader2 size={14} className="mh-spin" /> : <Save size={14} />}
        保存
      </button>
      <button
        type="button"
        className="btn"
        disabled={working || !id}
        onClick={() => void onReview(kind, id, toggle, {}, label)}
      >
        {spinning(toggle) ? (
          <Loader2 size={14} className="mh-spin" />
        ) : disabled ? (
          <Power size={14} />
        ) : (
          <PowerOff size={14} />
        )}
        {disabled ? '启用' : '禁用'}
      </button>
      <button
        type="button"
        className="btn danger"
        disabled={working || !id}
        onClick={() => void onReview(kind, id, 'delete', {}, label)}
      >
        {spinning('delete') ? <Loader2 size={14} className="mh-spin" /> : <Trash2 size={14} />}
        删除
      </button>
    </div>
  )
}

function PersonEditor({
  person,
  busy,
  onReview,
  onError,
}: {
  person: Person
  busy: string
  onReview: ReviewFn
  onError: (m: string) => void
}) {
  const id = str(person.profile_id ?? person.item_id ?? '')
  const [name, setName] = useState<string>(person.display_name ?? person.person_key ?? '')
  const [prefs, setPrefs] = useState<string>(() => JSON.stringify(person.preferences ?? {}, null, 2))
  const [note, setNote] = useState<string>(person.review_note ?? '')
  const label = personName(person)

  const save = (): void => {
    if (!name.trim()) {
      onError('显示名不能为空')
      return
    }
    let parsed: unknown
    try {
      parsed = JSON.parse(prefs.trim() || '{}')
    } catch {
      onError('偏好 JSON 格式错误，请检查后再保存')
      return
    }
    void onReview(
      'person',
      id,
      'update',
      { display_name: name.trim(), preferences: parsed, review_note: note.trim() },
      label,
    )
  }

  return (
    <div className="mh-editor">
      <div className="mh-editor-head">
        <span>
          <Settings2 size={15} />
          管理画像
        </span>
        <StatusPill status={person.status} />
      </div>
      <label className="mh-field">
        <span>显示名</span>
        <input value={name} onChange={(e: ChangeEvent<HTMLInputElement>) => setName(e.target.value)} />
      </label>
      <label className="mh-field">
        <span>偏好 JSON</span>
        <textarea
          rows={4}
          className="mh-mono"
          spellCheck={false}
          value={prefs}
          onChange={(e: ChangeEvent<HTMLTextAreaElement>) => setPrefs(e.target.value)}
        />
      </label>
      <label className="mh-field">
        <span>管理备注</span>
        <input
          value={note}
          placeholder="例如：已人工核对"
          onChange={(e: ChangeEvent<HTMLInputElement>) => setNote(e.target.value)}
        />
      </label>
      <ReviewActions
        kind="person"
        id={id}
        status={person.status}
        label={label}
        busy={busy}
        onSave={save}
        onReview={onReview}
      />
    </div>
  )
}

function FactEditor({
  fact,
  busy,
  onReview,
  onError,
}: {
  fact: Fact
  busy: string
  onReview: ReviewFn
  onError: (m: string) => void
}) {
  const id = str(fact.fact_id ?? fact.item_id ?? '')
  const [subject, setSubject] = useState<string>(fact.subject ?? '')
  const [predicate, setPredicate] = useState<string>(fact.predicate ?? '')
  const [object, setObject] = useState<string>(fact.object ?? '')
  const [note, setNote] = useState<string>(fact.review_note ?? '')
  const label = `${fact.subject ?? ''} ${factText(fact)}`.trim() || '这条事实'

  const save = (): void => {
    if (!subject.trim() || !predicate.trim()) {
      onError('主语和谓词不能为空')
      return
    }
    void onReview(
      'fact',
      id,
      'update',
      {
        subject: subject.trim(),
        predicate: predicate.trim(),
        object: object.trim(),
        review_note: note.trim(),
      },
      label,
    )
  }

  return (
    <div className="mh-editor">
      <div className="mh-editor-head">
        <span>
          <Settings2 size={15} />
          管理事实
        </span>
        <StatusPill status={fact.status} />
      </div>
      <div className="mh-fact-edit">
        <label className="mh-field">
          <span>主语</span>
          <input
            value={subject}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setSubject(e.target.value)}
          />
        </label>
        <label className="mh-field">
          <span>谓词</span>
          <input
            value={predicate}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setPredicate(e.target.value)}
          />
        </label>
        <label className="mh-field">
          <span>宾语</span>
          <input value={object} onChange={(e: ChangeEvent<HTMLInputElement>) => setObject(e.target.value)} />
        </label>
      </div>
      <label className="mh-field">
        <span>管理备注</span>
        <input
          value={note}
          placeholder="复核说明"
          onChange={(e: ChangeEvent<HTMLInputElement>) => setNote(e.target.value)}
        />
      </label>
      <ReviewActions
        kind="fact"
        id={id}
        status={fact.status}
        label={label}
        busy={busy}
        onSave={save}
        onReview={onReview}
      />
    </div>
  )
}

function PersonDetail({
  person,
  facts,
  edges,
  busy,
  onReview,
  onError,
}: {
  person: Person
  facts: Fact[]
  edges: Edge[]
  busy: string
  onReview: ReviewFn
  onError: (m: string) => void
}) {
  const name = personName(person)
  const tags = personTags(person)
  const relatedFacts = facts
    .filter((f) => `${f.subject ?? ''} ${f.predicate ?? ''} ${f.object ?? ''}`.includes(name))
    .slice(0, 6)
  const relatedEdges = edges
    .filter((e) => `${str(e.source_node)} ${e.relation ?? ''} ${str(e.target_node)}`.includes(name))
    .slice(0, 6)
  const storyline = Array.isArray(person.storyline) ? person.storyline : []
  const evidence =
    Array.isArray(person.recent_snippets) && person.recent_snippets.length
      ? person.recent_snippets
      : Array.isArray(person.evidence)
        ? person.evidence
        : []
  const conf = confRatio(person.confidence)

  return (
    <>
      <div className="mh-hero">
        <div className="mh-avatar big t0">{initial(name)}</div>
        <div className="mh-hero-text">
          <h3>{name}</h3>
          <p>
            {person.person_key || '群成员'} · {fmtNum(personCount(person))} 条相关发言
          </p>
        </div>
        <span className={`mh-pill ${conf >= 0.7 ? 'ok' : 'warn'}`}>置信 {fmtConf(person.confidence)}</span>
      </div>
      <Block title="画像标签" icon={<Tag size={14} />}>
        {tags.length ? <Chips items={tags} tone="green" max={14} /> : <p className="mh-muted">暂无标签</p>}
      </Block>
      <Block title="核心画像" icon={<Brain size={14} />}>
        <p>{personSummary(person)}</p>
      </Block>
      <Block title="属性">
        <KvGrid
          rows={[
            ['最近活跃', fmtTime(person.latest_time) || '未知'],
            ['画像来源', person.inferred ? '聊天片段推断' : 'LLM 长期画像'],
            ['更新时间', fmtTime(person.updated_at) || str(person.updated_at)],
            ['状态', statusText(person.status)],
          ]}
        />
      </Block>
      <Block title="性格归纳">
        <ObjView value={person.traits} tone="teal" />
      </Block>
      <Block title="偏好">
        <ObjView value={person.preferences} tone="amber" />
      </Block>
      <Block title="故事线" icon={<BookOpen size={14} />}>
        {storyline.length ? (
          <ol className="mh-timeline">
            {storyline.map((s, i) => (
              <li key={i}>{str(isObj(s) ? (s.text ?? s.summary ?? s) : s)}</li>
            ))}
          </ol>
        ) : (
          <p className="mh-muted">暂无故事线</p>
        )}
      </Block>
      <Block title="最近证据片段" icon={<MessageSquareQuote size={14} />}>
        <Quotes items={evidence} />
      </Block>
      <Block title="关联事实" icon={<Lightbulb size={14} />}>
        {relatedFacts.length ? (
          relatedFacts.map((f, i) => (
            <div className="mh-mini" key={`${fid(f)}-${i}`}>
              <strong>{f.subject}</strong>
              <span>{factText(f)}</span>
            </div>
          ))
        ) : (
          <p className="mh-muted">暂无直接关联事实。</p>
        )}
      </Block>
      <Block title="关系" icon={<Network size={14} />}>
        {relatedEdges.length ? (
          relatedEdges.map((e, i) => (
            <div className="mh-mini" key={`${itemId(e, 'e')}-${i}`}>
              <strong>{nodeLabel(e.source_node)}</strong>
              <span>
                {e.relation} → {nodeLabel(e.target_node)}
              </span>
            </div>
          ))
        ) : (
          <p className="mh-muted">暂无直接关系边。</p>
        )}
      </Block>
      {person.inferred ? (
        <div className="mh-note">
          <AlertTriangle size={15} />
          <span>这是根据聊天片段生成的推断画像；自动抽取生成正式人物画像后，可以在这里编辑保存。</span>
        </div>
      ) : (
        <PersonEditor
          key={`${pid(person)}:${person.updated_at ?? ''}:${person.status ?? ''}`}
          person={person}
          busy={busy}
          onReview={onReview}
          onError={onError}
        />
      )}
    </>
  )
}

function FactDetail({
  fact,
  busy,
  onReview,
  onError,
}: {
  fact: Fact
  busy: string
  onReview: ReviewFn
  onError: (m: string) => void
}) {
  const cat = fact.category || 'other'
  const sources = Array.isArray(fact.source_messages) ? fact.source_messages : []
  const uids = Array.isArray(fact.source_message_uids) ? fact.source_message_uids : []
  return (
    <>
      <div className="mh-fact-head">
        <Chips
          items={[
            '自动事实',
            fact.reviewed_at ? '已人工复核' : '未复核',
            catLabel(cat),
            confLabel(fact.confidence),
          ]}
          tone={toneOf(cat)}
        />
        <h3>{fact.subject || '事实'}</h3>
        <p>{factText(fact) || '—'}</p>
      </div>
      <Block title="来源消息" icon={<MessageSquareQuote size={14} />}>
        {sources.length ? (
          <Quotes items={sources} />
        ) : uids.length ? (
          <div className="mh-uids">
            {uids.slice(0, 8).map((u, i) => (
              <code key={`${str(u)}-${i}`}>{str(u)}</code>
            ))}
          </div>
        ) : (
          <p className="mh-muted">暂无来源记录</p>
        )}
      </Block>
      <Block title="属性">
        <KvGrid
          rows={[
            ['置信度', fmtConf(fact.confidence)],
            ['分类', catLabel(cat)],
            ['首次出现', fmtTime(fact.first_seen_time) || '--'],
            ['最近更新', fmtTime(fact.updated_at) || str(fact.updated_at)],
            ['更新方式', fact.reviewed_at ? '自动入库 + 人工复核' : '自动事实入库'],
            ['来源数量', `${fmtNum((sources.length ? sources : uids).length)} 条`],
          ]}
        />
      </Block>
      <FactEditor
        key={`${fid(fact)}:${fact.updated_at ?? ''}:${fact.status ?? ''}`}
        fact={fact}
        busy={busy}
        onReview={onReview}
        onError={onError}
      />
    </>
  )
}

function LatestExtraction({ run, group }: { run: ExtractionRun; group?: string }) {
  const finished = !!run.finished_at
  const success = finished && run.ok === true
  const failed = finished && run.ok === false
  const Icon = success ? CheckCircle2 : failed ? AlertTriangle : Clock
  return (
    <div className={'panel mh-run' + (failed ? ' failed' : '')} role="status">
      <strong>
        <Icon size={16} /> 最近提取{success ? '成功' : failed ? '失败' : '未确认完成'}
      </strong>
      {group && <span>{group}</span>}
      <span>
        {finished ? '完成' : '开始'}于 {fmtTime(run.finished_at || run.started_at) || '未知时间'}
      </span>
      <span>{fmtNum(num(run.message_count))} 条消息</span>
      {success && (
        <>
          <span>{fmtNum(num(run.facts_count))} 条事实</span>
          <span>{fmtNum(num(run.people_count))} 个人物</span>
        </>
      )}
      {failed && <span>{run.error || '请核对模型状态后重试。'}</span>}
      {!finished && <span>刷新查看结果</span>}
    </div>
  )
}

export function MemoryHub({ notify }: { notify: Notify }) {
  const notifyRef = useRef<Notify>(notify)
  useEffect(() => {
    notifyRef.current = notify
  }, [notify])
  const say = useCallback((message: string, isError?: boolean): void => {
    notifyRef.current(message, isError)
  }, [])
  const sayError = useCallback((message: string): void => say(message, true), [say])

  const [tab, setTab] = useState<Tab>('people')
  const chatGroups = useMemoryGroups(true)
  const { chat } = chatGroups
  const [latestRun, setLatestRun] = useState<ExtractionRun>()
  const [memoryError, setMemoryError] = useState('')
  const [semantic, setSemantic] = useState<Semantic | null>(null)
  const [loading, setLoading] = useState<boolean>(false)
  const [showDisabled, setShowDisabled] = useState<boolean>(true)
  const [busy, setBusy] = useState<string>('')
  const [peopleQuery, setPeopleQuery] = useState<string>('')
  const [personSel, setPersonSel] = useState<string>('')
  const [factQuery, setFactQuery] = useState<string>('')
  const [factCat, setFactCat] = useState<string>('all')
  const [factSel, setFactSel] = useState<string>('')
  const [storyTone, setStoryTone] = useState<'all' | StoryTone>('all')
  const [focus, setFocus] = useState<string>('')
  const [config, setConfig] = useState<Dict | null>(null)
  const [configLoading, setConfigLoading] = useState<boolean>(false)
  const [draft, setDraft] = useState<Record<string, DraftValue>>({})
  const changed = Object.keys(draft).length > 0
  const extract = isObj(config?.semantic_extract) ? config.semantic_extract : {}
  const current = { ...extract, ...draft }

  const reqRef = useRef<number>(0)
  const personDetailRef = useRef<HTMLDivElement>(null)
  const factDetailRef = useRef<HTMLDivElement>(null)

  const loadMemory = useCallback(async (target: string): Promise<void> => {
    const seq = ++reqRef.current
    setLoading(true)
    setMemoryError('')
    try {
      const res = await api<Dict>(`/api/memory/review?chat=${encodeURIComponent(target)}`)
      if (seq !== reqRef.current) return
      const run = Array.isArray(res.runs) ? res.runs[0] : undefined
      setLatestRun(
        isObj(run) && (!target || !run.chat_username || run.chat_username === target) ? run : undefined,
      )
      setSemantic(extractSemantic(res))
    } catch (e) {
      if (seq === reqRef.current) setMemoryError(errMsg(e))
    } finally {
      if (seq === reqRef.current) setLoading(false)
    }
  }, [])

  const loadConfig = useCallback(
    async (fresh = true): Promise<void> => {
      setConfigLoading(true)
      try {
        const res = await pageData<{ config?: Dict }>('/api/status-lite', fresh)
        setConfig(isObj(res.config) ? res.config : {})
        setDraft({})
      } catch (e) {
        say(`读取配置失败：${errMsg(e)}`, true)
      } finally {
        setConfigLoading(false)
      }
    },
    [say],
  )

  useEffect(() => {
    void loadConfig(false)
  }, [loadConfig])

  useEffect(() => {
    if (!chatGroups.pending && !chatGroups.error) void loadMemory(chat)
    return () => {
      ++reqRef.current
    }
  }, [chat, loadMemory, chatGroups.pending, chatGroups.error])

  const data = useMemo(
    () => ({
      people: visible<Person>(semantic?.people, showDisabled),
      facts: visible<Fact>(semantic?.facts, showDisabled),
      summaries: visible<Summary>(semantic?.summaries, showDisabled).filter((row) => row.synthetic !== true),
      edges: visible<Edge>(semantic?.edges, showDisabled),
    }),
    [semantic, showDisabled],
  )
  const totals = semantic?.totals ?? {}

  const latest = useMemo(() => {
    let max = 0
    for (const x of [...data.people, ...data.facts, ...data.summaries, ...data.edges]) {
      const t = toMs(x.updated_at) || toMs(x.latest_time) || toMs(x.end_time)
      if (t > max) max = t
    }
    return max
  }, [data])

  const reviewedCount = useMemo(() => data.facts.filter((f) => Boolean(f.reviewed_at)).length, [data.facts])
  const highConfCount = useMemo(
    () => data.facts.filter((f) => confRatio(f.confidence) >= 0.8).length,
    [data.facts],
  )

  const peopleSorted = useMemo(
    () => [...data.people].sort((a, b) => personScore(b) - personScore(a)),
    [data.people],
  )
  const peopleFiltered = useMemo(() => {
    const q = peopleQuery.trim().toLowerCase()
    if (!q) return peopleSorted
    return peopleSorted.filter((p) =>
      [personName(p), p.person_key ?? '', personSummary(p), personTags(p).join(' ')]
        .join(' ')
        .toLowerCase()
        .includes(q),
    )
  }, [peopleSorted, peopleQuery])
  const selectedPerson = peopleFiltered.find((p) => pid(p) === personSel) ?? peopleFiltered[0]

  const categories = useMemo(() => {
    const m = new Map<string, number>()
    for (const f of data.facts) {
      const k = f.category || 'other'
      m.set(k, (m.get(k) ?? 0) + 1)
    }
    return [...m.entries()]
      .sort((a, b) => b[1] - a[1])
      .map(([key, count]) => ({ key, count, label: catLabel(key), tone: toneOf(key) }))
  }, [data.facts])
  const effCat = factCat !== 'all' && categories.some((c) => c.key === factCat) ? factCat : 'all'
  const factsFiltered = useMemo(() => {
    const q = factQuery.trim().toLowerCase()
    return data.facts.filter((f) => {
      if (effCat !== 'all' && (f.category || 'other') !== effCat) return false
      if (!q) return true
      return `${f.subject ?? ''} ${f.predicate ?? ''} ${f.object ?? ''} ${f.category ?? ''} ${catLabel(f.category || 'other')}`
        .toLowerCase()
        .includes(q)
    })
  }, [data.facts, factQuery, effCat])
  const selectedFact = factsFiltered.find((f) => fid(f) === factSel) ?? factsFiltered[0]

  const stories = useMemo<Story[]>(() => {
    const out: Story[] = []
    data.summaries.forEach((s, i) => {
      out.push({
        key: `s-${itemId(s, String(i))}-${i}`,
        time: toMs(s.end_time) || toMs(s.updated_at),
        title: s.chat_display_name || '群摘要',
        text: str(s.summary),
        tags: tagsOf(s.topics),
        meta: `${fmtNum(num(s.message_count))} 条消息`,
        tone: 'summary',
      })
    })
    data.facts.slice(0, 30).forEach((f, i) => {
      out.push({
        key: `f-${fid(f)}-${i}`,
        time: toMs(f.last_seen_time) || toMs(f.updated_at),
        title: f.subject || '长期事实',
        text: factText(f),
        tags: [catLabel(f.category || 'other'), confLabel(f.confidence)],
        meta: `事实 · ${fmtConf(f.confidence)}`,
        tone: 'fact',
      })
    })
    data.people.slice(0, 12).forEach((p, i) => {
      const line = Array.isArray(p.storyline) ? p.storyline : []
      line.slice(0, 3).forEach((st, j) => {
        out.push({
          key: `p-${pid(p)}-${i}-${j}`,
          time: toMs(p.latest_time) || toMs(p.updated_at),
          title: personName(p),
          text: str(isObj(st) ? (st.text ?? st.summary ?? st) : st),
          tags: personTags(p).slice(0, 3),
          meta: '人物故事线',
          tone: 'person',
        })
      })
    })
    return out.filter((s) => s.text).sort((a, b) => b.time - a.time)
  }, [data])
  const storiesShown = useMemo(
    () => (storyTone === 'all' ? stories : stories.filter((s) => s.tone === storyTone)).slice(0, 40),
    [stories, storyTone],
  )
  const topicTags = useMemo(
    () =>
      uniq([
        ...data.summaries.flatMap((s) => tagsOf(s.topics)),
        ...data.facts.slice(0, 8).map((f) => catLabel(f.category || 'other')),
      ]),
    [data.summaries, data.facts],
  )

  const graph = useMemo(() => {
    const match = (s: string): boolean => !focus || s.includes(focus)
    const base = focus
      ? data.edges.filter((e) => match(nodeLabel(e.source_node)) || match(nodeLabel(e.target_node)))
      : [...data.edges].sort((a, b) => num(b.weight ?? b.confidence) - num(a.weight ?? a.confidence))
    const list = base.slice(0, 24)
    const deg = new Map<string, number>()
    for (const e of list) {
      for (const n of [nodeLabel(e.source_node), nodeLabel(e.target_node)]) {
        if (n) deg.set(n, (deg.get(n) ?? 0) + 1)
      }
    }
    let center = ''
    if (focus) {
      const keys = [...deg.keys()]
      center = keys.find((n) => n === focus) ?? keys.find((n) => n.includes(focus)) ?? focus
      if (!deg.has(center)) deg.set(center, 0)
    }
    const others = [...deg.entries()]
      .filter(([n]) => n !== center)
      .sort((a, b) => b[1] - a[1])
      .slice(0, 18)
      .map(([n]) => n)
    const pos = new Map<string, Point>()
    const CX = 180
    const CY = 146
    if (center) pos.set(center, { x: CX, y: CY })
    others.forEach((n, i) => {
      const a = (Math.PI * 2 * i) / Math.max(others.length, 1) - Math.PI / 2
      pos.set(n, { x: CX + Math.cos(a) * 132, y: CY + Math.sin(a) * 108 })
    })
    const lines: Array<{ key: string; a: Point; b: Point; rel: string }> = []
    list.forEach((e, i) => {
      const a = pos.get(nodeLabel(e.source_node))
      const b = pos.get(nodeLabel(e.target_node))
      if (a && b && a !== b) lines.push({ key: `${itemId(e, 'e')}-${i}`, a, b, rel: str(e.relation) })
    })
    const nodes = [...pos.entries()].map(([label, p]) => ({
      label,
      x: p.x,
      y: p.y,
      center: label === center,
      deg: deg.get(label) ?? 0,
    }))
    return { list, lines, nodes, center }
  }, [data.edges, focus])
  const focusPeople = peopleSorted.slice(0, 12)

  const review = useCallback<ReviewFn>(
    async (kind, id, action, fields, label) => {
      if (!id) {
        say('缺少记忆 ID，无法操作', true)
        return
      }
      if (action === 'delete' && !window.confirm(`确定删除「${label}」？\n删除后不可恢复。`)) return
      if (
        action === 'disable' &&
        !window.confirm(`确定禁用「${label}」？\n禁用后该记忆不再参与召回与回复，可随时重新启用。`)
      )
        return
      setBusy(`${kind}:${id}:${action}`)
      try {
        const res = await api<Dict>('/api/memory/review', { kind, id, action, fields, chat })
        if (isObj(res) && isObj(res.semantic_memory)) setSemantic(res.semantic_memory as Semantic)
        else await loadMemory(chat)
        const done: Record<ReviewAction, string> = {
          update: '已保存',
          activate: '已启用',
          disable: '已禁用',
          delete: '已删除',
        }
        say(`${done[action]}：${trunc(label, 24)}`)
      } catch (e) {
        say(`操作失败：${errMsg(e)}`, true)
      } finally {
        setBusy('')
      }
    },
    [chat, loadMemory, say],
  )

  const saveExtract = async () => {
    for (const [key, [label, min, max]] of Object.entries(limits)) {
      const num = Number(current[key])
      if (!Number.isInteger(num) || num < min || num > max)
        return say(label + '应在 ' + min + ' 至 ' + max + ' 之间', true)
    }
    setBusy('config')
    try {
      const res = await api<{ config: Dict }>('/api/config', { semantic_extract: draft })
      setConfig(res.config)
      setDraft({})
      say('自动提取设置已保存')
    } catch (e) {
      say(errMsg(e), true)
    } finally {
      setBusy('')
    }
  }
  const runExtract = async () => {
    const title = chatGroups.groups.find((c) => c.username === chat)?.display_name || chat
    if (
      !chat ||
      !window.confirm(
        '将读取「' +
          title +
          '」最近 ' +
          extract.limit +
          ' 条消息并调用模型写入记忆，可能产生费用。是否继续？',
      )
    )
      return
    setBusy('extract')
    try {
      const result = await api('/api/extract-memory', {
        chat,
        limit: extract.limit,
        batch_size: extract.batch_size,
      })
      if (result.ok !== true || result.chat_username !== chat || !result.run_id)
        throw new Error('未确认提取结果，请核对最近一次记录。')
      say('已处理 ' + fmtNum(num(result.message_count)) + ' 条消息')
    } catch (e) {
      say(errMsg(e), true)
    } finally {
      await loadMemory(chat)
      setBusy('')
    }
  }

  const onChatChange = (e: ChangeEvent<HTMLSelectElement>): void => {
    setSemantic(null)
    setLatestRun(undefined)
    ++reqRef.current
    chatGroups.select(e.target.value)
    setPersonSel('')
    setFactSel('')
    setFocus('')
  }

  const selectPerson = (id: string): void => {
    setPersonSel(id)
    revealOnNarrow(personDetailRef.current)
  }
  const selectFact = (id: string): void => {
    setFactSel(id)
    revealOnNarrow(factDetailRef.current)
  }

  const tabs: Array<{ key: Tab; label: string; icon: ReactNode; count?: number }> = [
    { key: 'people', label: '人物', icon: <Users size={15} />, count: data.people.length },
    { key: 'facts', label: '事实', icon: <Lightbulb size={15} />, count: data.facts.length },
    { key: 'stories', label: '故事线', icon: <BookOpen size={15} />, count: stories.length },
    { key: 'graph', label: '关系图', icon: <Network size={15} />, count: data.edges.length },
    { key: 'layers', label: '记忆层', icon: <Layers size={15} /> },
  ]

  const stats: Array<{
    key: string
    label: string
    value: string
    hint: string
    icon: ReactNode
    tone: Tone
  }> = [
    {
      key: 'people',
      label: '人物画像',
      value: fmtNum(data.people.length),
      hint: `${fmtNum(data.people.filter((p) => !p.inferred).length)} 个 LLM 画像`,
      icon: <Users size={16} />,
      tone: 'green',
    },
    {
      key: 'facts',
      label: '长期事实',
      value: fmtNum(num(totals.facts) || data.facts.length),
      hint: `${fmtNum(reviewedCount)} 条已复核`,
      icon: <Lightbulb size={16} />,
      tone: 'amber',
    },
    {
      key: 'summaries',
      label: '群摘要',
      value: fmtNum(data.summaries.length),
      hint: '短期上下文',
      icon: <BookOpen size={16} />,
      tone: 'teal',
    },
    {
      key: 'edges',
      label: '关系边',
      value: fmtNum(num(totals.edges) || data.edges.length),
      hint: '成员与话题',
      icon: <Network size={16} />,
      tone: 'rose',
    },
    {
      key: 'fresh',
      label: '最近更新',
      value: relTime(latest),
      hint: latest ? '最近一次记忆更新' : '等待抽取',
      icon: <Clock size={16} />,
      tone: 'slate',
    },
  ]

  const layers: Array<{
    key: string
    title: string
    desc: string
    count: number
    icon: ReactNode
    tone: Tone
  }> = [
    {
      key: 'summary',
      title: '群摘要层',
      desc: '按时间窗口压缩聊天，形成短期上下文',
      count: data.summaries.length,
      icon: <BookOpen size={18} />,
      tone: 'teal',
    },
    {
      key: 'fact',
      title: '长期事实层',
      desc: '主语-谓词-宾语三元组，可人工复核',
      count: num(totals.facts) || data.facts.length,
      icon: <Lightbulb size={18} />,
      tone: 'amber',
    },
    {
      key: 'person',
      title: '人物画像层',
      desc: '性格、偏好、故事线与证据',
      count: data.people.length,
      icon: <Users size={18} />,
      tone: 'green',
    },
    {
      key: 'edge',
      title: '关系图谱层',
      desc: '成员之间及与话题的关系边',
      count: num(totals.edges) || data.edges.length,
      icon: <Network size={18} />,
      tone: 'rose',
    },
  ]

  const firstLoad = (loading || chatGroups.pending) && semantic === null
  const selectedGroup = chatGroups.groups.find((row) => row.username === chat)
  const source = chat ? selectedGroup : chatGroups.groups.find((row) => row.source === 'workspace')

  return (
    <section className="panel-MemoryHub">
      <div className="mh-toolbar panel">
        <label className="mh-select">
          <Users size={15} />
          <select
            disabled={!!busy || chatGroups.pending}
            value={chat}
            onChange={onChatChange}
            aria-label="选择群聊"
          >
            <option value="">{chatGroups.pending && !chat ? '核对群组…' : '全部群聊'}</option>
            {chatGroups.groups.length > 0 && (
              <optgroup label={`群聊（${chatGroups.groups.length}）`}>
                {chatGroups.groups.map((c) => (
                  <option key={c.username} value={c.username}>
                    {c.display_name || c.username}
                    {c.display_name &&
                    chatGroups.groups.some(
                      (other) => other.username !== c.username && other.display_name === c.display_name,
                    )
                      ? ' · ' + c.username
                      : ''}
                  </option>
                ))}
              </optgroup>
            )}
          </select>
        </label>
        <div className="mh-toolbar-btns">
          <button
            type="button"
            className={`btn ghost ${showDisabled ? 'on' : ''}`}
            onClick={() => setShowDisabled((v) => !v)}
            title={showDisabled ? '当前显示已禁用记忆' : '当前仅显示启用中的记忆'}
          >
            {showDisabled ? <Eye size={14} /> : <EyeOff size={14} />}
            <span>{showDisabled ? '含已禁用' : '仅启用'}</span>
          </button>
          <button
            type="button"
            className="btn"
            onClick={() => {
              setSemantic(null)
              chatGroups.refresh()
            }}
            disabled={loading || !!busy || chatGroups.pending}
          >
            <RefreshCw size={14} className={loading ? 'mh-spin' : ''} />
            <span>刷新</span>
          </button>
        </div>
      </div>

      {source && (
        <small className="mh-muted">
          <strong>{source.source === 'workspace' ? '工作台收录' : '微信归档'}</strong>
          {' · '}
          {source.source_note ||
            (source.source === 'workspace'
              ? '仅收录已核验群中收到且带发言者的消息，普通记录保留 30 天。'
              : '仅显示已导入归档中的记录。')}
          {selectedGroup?.archived_only && ' 当前仅保留历史记录。'}
        </small>
      )}
      <div className="mh-stats">
        {stats.map((s) => (
          <div key={s.key} className={`mh-stat ${s.tone}`}>
            <span className="mh-stat-icon">{s.icon}</span>
            <div>
              <span className="mh-stat-label">{s.label}</span>
              <strong>{firstLoad ? '…' : s.value}</strong>
              <small>{s.hint}</small>
            </div>
          </div>
        ))}
      </div>

      <nav className="mh-tabs" role="tablist" aria-label="记忆管理分区">
        {tabs.map((t) => (
          <button
            key={t.key}
            type="button"
            role="tab"
            aria-selected={tab === t.key}
            className={`mh-tab ${tab === t.key ? 'active' : ''}`}
            onClick={() => setTab(t.key)}
          >
            {t.icon}
            <span>{t.label}</span>
            {t.count !== undefined && <b>{t.count > 999 ? '999+' : t.count}</b>}
          </button>
        ))}
      </nav>

      {(chatGroups.error || memoryError) && tab !== 'layers' ? (
        <div className="errorbar" role="alert">
          {chatGroups.error ? '群目录读取失败，' + chatGroups.error : '记忆读取失败，' + memoryError}
          <button type="button" onClick={chatGroups.refresh} disabled={chatGroups.pending}>
            重试
          </button>
        </div>
      ) : firstLoad && tab !== 'layers' ? (
        <div className="mh-loading panel">
          <Loader2 size={18} className="mh-spin" />
          正在读取记忆…
        </div>
      ) : (
        <div className="mh-body">
          {tab === 'people' && (
            <div className="mh-split">
              <div className="mh-col panel">
                <div className="mh-search">
                  <Search size={15} />
                  <input
                    value={peopleQuery}
                    placeholder="搜索成员、标签或画像"
                    onChange={(e: ChangeEvent<HTMLInputElement>) => setPeopleQuery(e.target.value)}
                  />
                  {peopleQuery && (
                    <button
                      type="button"
                      className="mh-clear"
                      onClick={() => setPeopleQuery('')}
                      aria-label="清空搜索"
                    >
                      <X size={14} />
                    </button>
                  )}
                </div>
                <div className="mh-person-list">
                  {peopleFiltered.length ? (
                    peopleFiltered.map((p, i) => {
                      const id = pid(p)
                      const active = selectedPerson ? pid(selectedPerson) === id : false
                      const conf = confRatio(p.confidence)
                      return (
                        <button
                          type="button"
                          key={`${id}-${i}`}
                          className={`mh-person ${active ? 'active' : ''} ${p.status === 'disabled' ? 'off' : ''}`}
                          onClick={() => selectPerson(id)}
                        >
                          <div className="mh-person-top">
                            <div className={`mh-avatar t${i % 4}`}>{initial(personName(p))}</div>
                            <div className="mh-person-name">
                              <strong>{personName(p)}</strong>
                              <span>{p.person_key || '群成员'}</span>
                            </div>
                            <em className={conf >= 0.7 ? 'ok' : 'warn'}>{fmtConf(p.confidence)}</em>
                          </div>
                          <p className="mh-clamp">{personSummary(p)}</p>
                          <Chips items={personTags(p)} tone="green" max={4} />
                          <div className="mh-person-foot">
                            <span>{fmtNum(personCount(p))} 条发言</span>
                            {p.inferred && <span className="mh-badge">推断</span>}
                            {p.status === 'disabled' && <span className="mh-badge warn">已禁用</span>}
                            <span className="mh-grow">{fmtTime(p.latest_time)}</span>
                          </div>
                        </button>
                      )
                    })
                  ) : (
                    <Empty
                      text={data.people.length ? '没有匹配的人物画像' : '暂无人物画像，等待下一轮记忆抽取'}
                    />
                  )}
                </div>
              </div>
              <div className="mh-col panel mh-detail" ref={personDetailRef}>
                {selectedPerson ? (
                  <PersonDetail
                    person={selectedPerson}
                    facts={data.facts}
                    edges={data.edges}
                    busy={busy}
                    onReview={review}
                    onError={sayError}
                  />
                ) : (
                  <Empty text="暂无人物画像。后台会自动抽取并生成画像。" />
                )}
              </div>
            </div>
          )}

          {tab === 'facts' && (
            <div className="mh-facts">
              <div className="mh-fact-bar panel">
                <div className="mh-search">
                  <Search size={15} />
                  <input
                    value={factQuery}
                    placeholder="搜索主语、谓词、宾语或分类"
                    onChange={(e: ChangeEvent<HTMLInputElement>) => setFactQuery(e.target.value)}
                  />
                  {factQuery && (
                    <button
                      type="button"
                      className="mh-clear"
                      onClick={() => setFactQuery('')}
                      aria-label="清空搜索"
                    >
                      <X size={14} />
                    </button>
                  )}
                </div>
                <div className="mh-filter-chips">
                  <button
                    type="button"
                    className={`mh-fchip ${effCat === 'all' ? 'active' : ''}`}
                    onClick={() => setFactCat('all')}
                  >
                    全部<b>{data.facts.length}</b>
                  </button>
                  {categories.map((c) => (
                    <button
                      type="button"
                      key={c.key}
                      className={`mh-fchip ${c.tone} ${effCat === c.key ? 'active' : ''}`}
                      onClick={() => setFactCat(c.key)}
                    >
                      {c.label}
                      <b>{c.count}</b>
                    </button>
                  ))}
                </div>
                <div className="mh-auto-status">
                  <span>
                    <CheckCircle2 size={13} /> 已复核 {fmtNum(reviewedCount)}
                  </span>
                  <span>
                    <Clock size={13} /> 待复核 {fmtNum(data.facts.length - reviewedCount)}
                  </span>
                  <span>
                    <Sparkles size={13} /> 高置信 {fmtNum(highConfCount)}
                  </span>
                </div>
              </div>
              <div className="mh-split">
                <div className="mh-col panel mh-lanes">
                  {factsFiltered.length ? (
                    categories
                      .filter((c) => effCat === 'all' || c.key === effCat)
                      .map((c) => {
                        const laneFacts = factsFiltered.filter((f) => (f.category || 'other') === c.key)
                        if (!laneFacts.length) return null
                        return (
                          <section key={c.key} className={`mh-lane ${c.tone}`}>
                            <h4 className="mh-lane-head">
                              {c.label}
                              <span>{fmtNum(laneFacts.length)}</span>
                            </h4>
                            {laneFacts.slice(0, 40).map((f, i) => {
                              const id = fid(f)
                              const active = selectedFact ? fid(selectedFact) === id : false
                              return (
                                <button
                                  type="button"
                                  key={`${id}-${i}`}
                                  className={`mh-fact-card ${active ? 'active' : ''} ${f.status === 'disabled' ? 'off' : ''}`}
                                  onClick={() => selectFact(id)}
                                >
                                  <strong>{f.subject || '事实'}</strong>
                                  <p>{factText(f)}</p>
                                  <div className="mh-fact-meta">
                                    <span>{fmtConf(f.confidence)}</span>
                                    {f.reviewed_at ? (
                                      <span className="ok">
                                        <CheckCircle2 size={12} />
                                        已复核
                                      </span>
                                    ) : (
                                      <span>未复核</span>
                                    )}
                                    {f.status === 'disabled' && <span className="warn">已禁用</span>}
                                    <span className="mh-grow">{fmtTime(f.updated_at)}</span>
                                  </div>
                                </button>
                              )
                            })}
                          </section>
                        )
                      })
                  ) : (
                    <Empty text={data.facts.length ? '没有匹配的事实' : '暂无长期事实，等待自动抽取。'} />
                  )}
                </div>
                <div className="mh-col panel mh-detail" ref={factDetailRef}>
                  {selectedFact ? (
                    <FactDetail fact={selectedFact} busy={busy} onReview={review} onError={sayError} />
                  ) : (
                    <Empty text="选择一条事实查看证据链和管理操作。" />
                  )}
                </div>
              </div>
            </div>
          )}

          {tab === 'stories' && (
            <div className="mh-stories panel">
              <div className="mh-story-head">
                {topicTags.length ? (
                  <Chips items={topicTags} tone="teal" max={10} />
                ) : (
                  <span className="mh-muted">暂无话题标签</span>
                )}
                <div className="mh-seg" role="group" aria-label="故事类型">
                  {(['all', 'summary', 'fact', 'person'] as const).map((t) => (
                    <button
                      type="button"
                      key={t}
                      className={storyTone === t ? 'active' : ''}
                      onClick={() => setStoryTone(t)}
                    >
                      {STORY_TONE_LABEL[t]}
                    </button>
                  ))}
                </div>
              </div>
              {storiesShown.length ? (
                <ol className="mh-story-list">
                  {storiesShown.map((s) => (
                    <li key={s.key} className={`mh-story ${s.tone}`}>
                      <div className="mh-story-time">
                        <strong>{s.time ? fmtTime(s.time) : '--'}</strong>
                        <span>{s.meta}</span>
                      </div>
                      <div className="mh-story-body">
                        <h4>{s.title}</h4>
                        <p>{s.text}</p>
                        <Chips
                          items={s.tags}
                          tone={s.tone === 'summary' ? 'teal' : s.tone === 'fact' ? 'amber' : 'green'}
                          max={4}
                        />
                      </div>
                    </li>
                  ))}
                </ol>
              ) : (
                <Empty text="暂无群记忆故事线，等待自动抽取。" />
              )}
            </div>
          )}

          {tab === 'graph' && (
            <div className="mh-graph-wrap">
              <div className="mh-focus panel">
                <button
                  type="button"
                  className={`mh-focus-item ${focus === '' ? 'active' : ''}`}
                  onClick={() => setFocus('')}
                >
                  <div className="mh-avatar t1">
                    <Network size={14} />
                  </div>
                  <div>
                    <strong>全部关系</strong>
                    <span>{fmtNum(data.edges.length)} 条边</span>
                  </div>
                </button>
                {focusPeople.map((p, i) => {
                  const name = personName(p)
                  return (
                    <button
                      type="button"
                      key={`${pid(p)}-${i}`}
                      className={`mh-focus-item ${focus === name ? 'active' : ''}`}
                      onClick={() => setFocus(name)}
                    >
                      <div className={`mh-avatar t${i % 4}`}>{initial(name)}</div>
                      <div>
                        <strong>{name}</strong>
                        <span>{fmtNum(personCount(p))} 条发言</span>
                      </div>
                    </button>
                  )
                })}
              </div>
              <div className="mh-graph panel">
                <div className="mh-graph-head">
                  <span>
                    <Network size={15} />
                    {focus ? `聚焦：${focus}` : '关系总览'}
                    <small>{fmtNum(graph.list.length)} 条边</small>
                  </span>
                  {focus && (
                    <button type="button" className="btn ghost" onClick={() => setFocus('')}>
                      <X size={14} />
                      取消聚焦
                    </button>
                  )}
                </div>
                {graph.nodes.length ? (
                  <svg className="mh-graph-svg" viewBox="0 0 360 300" role="img" aria-label="成员关系图">
                    {graph.lines.map((l) => (
                      <g key={l.key}>
                        <line className="mh-edge" x1={l.a.x} y1={l.a.y} x2={l.b.x} y2={l.b.y} />
                        {graph.lines.length <= 14 && l.rel && (
                          <text className="mh-edge-label" x={(l.a.x + l.b.x) / 2} y={(l.a.y + l.b.y) / 2 - 3}>
                            {trunc(l.rel, 6)}
                          </text>
                        )}
                      </g>
                    ))}
                    {graph.nodes.map((n, i) => {
                      const r = n.center ? 24 : 12 + Math.min(n.deg, 4) * 2
                      return (
                        <g
                          key={n.label}
                          className={`mh-node t${i % 4} ${n.center ? 'center' : ''}`}
                          transform={`translate(${n.x},${n.y})`}
                          role="button"
                          tabIndex={0}
                          aria-label={`聚焦 ${n.label}`}
                          onClick={() => setFocus(n.label)}
                          onKeyDown={(e: KeyboardEvent<SVGGElement>) => {
                            if (e.key === 'Enter' || e.key === ' ') {
                              e.preventDefault()
                              setFocus(n.label)
                            }
                          }}
                        >
                          <circle r={r} />
                          <text className="mh-node-init" y={4}>
                            {initial(n.label)}
                          </text>
                          <text className="mh-node-label" y={r + 12}>
                            {trunc(n.label, 6)}
                          </text>
                        </g>
                      )
                    })}
                  </svg>
                ) : (
                  <Empty text={focus ? `「${focus}」暂无关系边` : '暂无关系边，等待自动抽取。'} />
                )}
                {graph.list.length > 0 && (
                  <ul className="mh-edge-list">
                    {graph.list.slice(0, 12).map((e, i) => (
                      <li key={`${itemId(e, 'e')}-${i}`}>
                        <strong>{nodeLabel(e.source_node)}</strong>
                        <span className="rel">{e.relation || '关联'}</span>
                        <strong>{nodeLabel(e.target_node)}</strong>
                        <em>{fmtConf(e.confidence ?? e.weight)}</em>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </div>
          )}

          {tab === 'layers' && (
            <div className="mh-layers">
              {chatGroups.error || memoryError ? (
                <div className="errorbar" role="alert">
                  无法核对提取记录，{chatGroups.error || memoryError}
                </div>
              ) : firstLoad ? (
                <small className="mh-muted">正在核对提取记录…</small>
              ) : latestRun ? (
                <LatestExtraction
                  run={latestRun}
                  group={
                    chat
                      ? undefined
                      : chatGroups.groups.find((row) => row.username === latestRun.chat_username)
                          ?.display_name
                  }
                />
              ) : (
                <small className="mh-muted">当前范围还没有提取记录。</small>
              )}
              <div className="mh-layer-flow">
                {layers.map((l) => (
                  <article key={l.key} className={`mh-layer panel ${l.tone}`}>
                    <div className="mh-layer-icon">{l.icon}</div>
                    <div className="mh-layer-text">
                      <strong>{l.title}</strong>
                      <p>{l.desc}</p>
                    </div>
                    <b>{firstLoad ? '…' : fmtNum(l.count)}</b>
                  </article>
                ))}
              </div>
              <div className="mh-settings-head">
                <div>
                  <strong>
                    <Settings2 size={15} />
                    语义记忆设置
                  </strong>
                  <span>自动提取使用已保存的范围。手动提取只处理页首选中的群聊。</span>
                </div>
                <div className="mh-toolbar-btns">
                  <button
                    type="button"
                    className="btn"
                    onClick={() => void loadConfig()}
                    disabled={configLoading || !!busy || changed}
                  >
                    <RefreshCw size={14} /> 重载
                  </button>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => void runExtract()}
                    disabled={
                      !chat || !!busy || chatGroups.pending || !!chatGroups.error || changed || !extract.limit
                    }
                  >
                    {busy === 'extract' ? '提取中…' : chat ? '提取当前群记忆' : '请先在页首选择群聊'}
                  </button>
                </div>
              </div>
              {!Object.keys(extract).length ? (
                <Empty text={configLoading ? '正在读取配置…' : '记忆设置暂不可用'} />
              ) : (
                <article className="mh-config panel">
                  <header>
                    <label className="mh-switch">
                      <input
                        type="checkbox"
                        checked={current.enabled === true}
                        disabled={!!busy}
                        onChange={(e) => setDraft({ ...draft, enabled: e.target.checked })}
                      />{' '}
                      自动提取
                    </label>
                    <div className="mh-config-btns">
                      <button
                        className="btn"
                        type="button"
                        disabled={!changed || !!busy}
                        onClick={() => setDraft({})}
                      >
                        <RotateCcw size={14} />
                        撤销
                      </button>
                      <button
                        className="btn primary"
                        type="button"
                        disabled={!changed || !!busy}
                        onClick={() => void saveExtract()}
                      >
                        <Save size={14} />
                        保存
                      </button>
                    </div>
                  </header>
                  <div className="mh-config-grid">
                    <label className="mh-cfield">
                      自动提取范围
                      <select
                        disabled={!!busy}
                        value={str(current.chat_username)}
                        onChange={(e) => setDraft({ ...draft, chat_username: e.target.value })}
                      >
                        <option value="">全部群聊</option>
                        {current.chat_username &&
                        !chatGroups.groups.some((c) => c.username === current.chat_username) ? (
                          <option value={str(current.chat_username)}>已绑定群聊（待同步）</option>
                        ) : null}
                        {chatGroups.groups.map((c) => (
                          <option key={c.username} value={c.username}>
                            {c.display_name || c.username}
                          </option>
                        ))}
                      </select>
                    </label>
                    {Object.entries(limits).map(([key, [label, min, max]]) => (
                      <label className="mh-cfield" key={key}>
                        {label}
                        <input
                          type="number"
                          disabled={!!busy}
                          min={min}
                          max={max}
                          value={str(current[key])}
                          onChange={(e) => setDraft({ ...draft, [key]: e.target.value })}
                        />
                      </label>
                    ))}
                  </div>
                </article>
              )}
            </div>
          )}
        </div>
      )}
    </section>
  )
}
