import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type FormEvent,
  type ReactNode,
} from 'react'
import {
  Boxes,
  CircleCheck,
  CircleX,
  Copy,
  Download,
  FileUp,
  FileText,
  Globe,
  FlaskConical,
  Image as ImageIcon,
  KeyRound,
  ListChecks,
  LoaderCircle,
  PackagePlus,
  Power,
  Puzzle,
  RefreshCw,
  Save,
  ScrollText,
  Search,
  Send,
  Settings2,
  ShieldAlert,
  ShieldCheck,
  Smile,
  Sparkles,
  Trash2,
  TriangleAlert,
  Wifi,
  X,
  Zap,
  type LucideIcon,
} from 'lucide-react'
import { api, pageData, type Notify } from './api'
import './SkillStudio.css'

type Config = Record<string, unknown>

import { SkillHealth, healthLabel, type Readiness } from './SkillHealth'
interface Skill {
  readiness?: Readiness
  skill_id: string
  name?: string
  description?: string
  enabled?: boolean
  source?: string
  version?: string
  triggers?: string[]
  permissions?: string[]
  config?: Config
}

interface SkillRun {
  run_id?: string | number
  id?: string | number
  skill_id: string
  status?: string
  created_at?: string
  error?: string
  summary?: string
  output?: unknown
}

interface SkillsPayload {
  skills?: Skill[]
  runs?: SkillRun[]
}

interface ImageForm {
  vision_engine: string
  enabled: boolean
  auto_enabled: boolean
  auto_analyze_image_messages: boolean
  use_active_profile: boolean
  profile_id: string
  base_url: string
  model: string
  allow_empty_api_key: boolean
  temperature: string
  max_tokens: string
  timeout_seconds: string
  cache_hours: string
  prompt: string
  api_key: string
}

interface MemeForm {
  enabled: boolean
  auto_enabled: boolean
  probability: string
  default_keyword: string
  api_url: string
  page: string
  num: string
}

interface ExportInfo {
  skillId: string
  filename: string
  base64: string
}

interface ModelResultState {
  kind: 'models' | 'test'
  data: Config
}

interface ImageUpload {
  filename: string
  mime_type: string
  data: string
}

type Tab = 'config' | 'test' | 'runs' | 'import'
type ListFilter = 'all' | 'enabled' | 'disabled' | 'custom'
type RunFilter = 'all' | 'failed' | 'current'
type SkillKind = 'image' | 'meme' | 'web' | 'article' | 'json'
export const BUILTIN_LABELS: Record<string, string> = {
  'image-understanding': '图片理解',
  'meme-sender': '表情包',
  'web-search': '联网搜索',
  'official-account-reader': '公众号文章识别',
}

const MASK = '••••••••'
const SECRET_KEY_RE =
  /(^|[_-])(api_?key|secret|token|password|passwd|cookie|authorization|access_?key|private_?key)$/i
const MEME_DEFAULT_URL = 'https://api.suol.cc/v1/meme.php'
const MAX_UPLOAD_BYTES = 8_000_000

const PERMISSION_LABELS: Record<string, string> = {
  script_exec: '脚本执行',
  send_image: '发送图片',
  send_text: '发送文字',
  send_message: '发送消息',
  send_messages: '发送消息',
  read_messages: '读取消息',
  read_message: '读取消息',
  read_media: '读取媒体',
  read_images: '读取图片',
  network: '网络访问',
  http: '网络访问',
  llm: '调用模型',
  model: '调用模型',
  file_read: '读取文件',
  file_write: '写入文件',
  memory: '记忆读写',
}

const IMPORT_TYPES: { value: string; label: string }[] = [
  { value: 'openapi_json', label: 'OpenAPI JSON' },
  { value: 'skill_md', label: 'SKILL.md' },
  { value: 'zip_base64', label: 'ZIP（Base64）' },
  { value: 'openapi_yaml', label: 'OpenAPI YAML' },
]

const TABS: { id: Tab; label: string; icon: LucideIcon }[] = [
  { id: 'config', label: '配置', icon: Settings2 },
  { id: 'test', label: '测试', icon: FlaskConical },
  { id: 'runs', label: '运行日志', icon: ScrollText },
  { id: 'import', label: '导入', icon: PackagePlus },
]

const LIST_FILTERS: { id: ListFilter; label: string }[] = [
  { id: 'all', label: '全部' },
  { id: 'enabled', label: '启用' },
  { id: 'disabled', label: '禁用' },
  { id: 'custom', label: '自定义' },
]

const RUN_FILTERS: { id: RunFilter; label: string }[] = [
  { id: 'all', label: '全部' },
  { id: 'failed', label: '失败' },
  { id: 'current', label: '当前技能' },
]

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
}

function str(v: unknown, d = ''): string {
  if (typeof v === 'string') return v
  if (typeof v === 'number' && Number.isFinite(v)) return String(v)
  return d
}

function patchFor(edited: Config, original: Config): Config {
  return Object.fromEntries(
    Object.entries(edited).filter(
      ([key, value]) =>
        !key.endsWith('_configured') &&
        !key.endsWith('_tail') &&
        JSON.stringify(value) !== JSON.stringify(original[key]),
    ),
  )
}

function checkNumbers(fields: Record<string, [string, number, number, boolean?]>): void {
  for (const [label, [raw, min, max, decimal]] of Object.entries(fields)) {
    const n = Number(raw)
    if (!raw.trim() || !Number.isFinite(n) || n < min || n > max || (!decimal && !Number.isInteger(n))) {
      throw new Error(`${label}需要填写 ${min} 至 ${max} 之间的${decimal ? '数字' : '整数'}`)
    }
  }
}

function checkedHttpUrl(text: string): URL {
  let u: URL
  try {
    u = new URL(text)
  } catch {
    throw new Error('请填写完整的网址')
  }
  if (!['https:', 'http:'].includes(u.protocol) || u.username || u.password || u.hash) {
    throw new Error('请填写不含登录信息的 HTTP 或 HTTPS 地址')
  }
  return u
}

function num(v: unknown, d: number): number {
  if (typeof v === 'number' && Number.isFinite(v)) return v
  if (typeof v === 'string' && v.trim() !== '' && Number.isFinite(Number(v))) return Number(v)
  return d
}

function bool(v: unknown, d: boolean): boolean {
  return typeof v === 'boolean' ? v : d
}

function toNum(s: string, d: number): number {
  const n = Number(s)
  return s.trim() === '' || !Number.isFinite(n) ? d : n
}

function errMsg(e: unknown): string {
  if (e instanceof Error) return e.message
  return typeof e === 'string' ? e : '未知错误'
}

function errPayload(e: unknown): Config | null {
  if (typeof e === 'object' && e !== null && 'payload' in e) {
    const p = (e as { payload?: unknown }).payload
    return isRecord(p) ? p : null
  }
  return null
}

function maskSecrets(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(maskSecrets)
  if (isRecord(v)) {
    const out: Record<string, unknown> = {}
    for (const [k, val] of Object.entries(v)) {
      out[k] = SECRET_KEY_RE.test(k) && typeof val === 'string' && val !== '' ? MASK : maskSecrets(val)
    }
    return out
  }
  return v
}

function restoreSecrets(edited: unknown, original: unknown): unknown {
  if (Array.isArray(edited)) {
    return edited.map((item, i) => restoreSecrets(item, Array.isArray(original) ? original[i] : undefined))
  }
  if (isRecord(edited)) {
    const orig = isRecord(original) ? original : {}
    const out: Record<string, unknown> = {}
    for (const [k, val] of Object.entries(edited)) {
      if (val === MASK) {
        const o = orig[k]
        if (typeof o === 'string' && o !== '') out[k] = o
        continue
      }
      out[k] = restoreSecrets(val, orig[k])
    }
    return out
  }
  return edited
}

function skillKind(id: string): SkillKind {
  if (id === 'image-understanding') return 'image'
  if (id === 'meme-sender') return 'meme'
  if (id === 'web-search') return 'web'
  if (id === 'official-account-reader') return 'article'
  return 'json'
}

function skillName(s: Skill): string {
  return (s.source === 'builtin' && BUILTIN_LABELS[s.skill_id]) || s.name?.trim() || s.skill_id
}

function SkillGlyph({ id, size }: { id: string; size: number }) {
  const kind = skillKind(id)
  if (kind === 'image') return <ImageIcon size={size} aria-hidden="true" />
  if (kind === 'meme') return <Smile size={size} aria-hidden="true" />
  if (kind === 'web') return <Globe size={size} aria-hidden="true" />
  if (kind === 'article') return <FileText size={size} aria-hidden="true" />
  return <Puzzle size={size} aria-hidden="true" />
}

function permissionLabel(p: string): string {
  return PERMISSION_LABELS[p] ?? p
}

function statusLabel(s: string | undefined): string {
  switch (s) {
    case 'success':
    case 'ok':
    case 'completed':
    case 'done':
      return '成功'
    case 'failed':
    case 'error':
      return '失败'
    case 'running':
      return '运行中'
    case 'skipped':
      return '已跳过'
    default:
      return s || '未知'
  }
}

function isFailed(s: string | undefined): boolean {
  return s === 'failed' || s === 'error'
}

function fmtTime(s: string | undefined): string {
  if (!s) return ''
  const when = new Date(s)
  return !Number.isNaN(when.getTime()) && /(?:Z|[+-]\d\d:?\d\d)$/.test(s)
    ? when.toLocaleString('zh-CN', { timeZone: 'Asia/Shanghai', hour12: false })
    : s.replace('T', ' ').slice(0, 19)
}

function truncate(s: string, n: number): string {
  return s.length > n ? `${s.slice(0, n)}…` : s
}

function imageFormFrom(c: Config): ImageForm {
  return {
    enabled: bool(c.enabled, true),
    auto_enabled: bool(c.auto_enabled, true),
    auto_analyze_image_messages: bool(c.auto_analyze_image_messages, false),
    vision_engine: str(c.vision_engine, 'auto'),
    use_active_profile: bool(c.use_active_profile, false),
    profile_id: str(c.profile_id),
    base_url: str(c.base_url),
    model: str(c.model),
    allow_empty_api_key: bool(c.allow_empty_api_key, false),
    temperature: String(num(c.temperature, 0.2)),
    max_tokens: String(num(c.max_tokens, 256)),
    timeout_seconds: String(num(c.timeout_seconds, 20)),
    cache_hours: String(num(c.cache_hours, 720)),
    prompt: str(c.prompt),
    api_key: '',
  }
}

function buildImageConfig(f: ImageForm, fb: Config): Config {
  const cfg: Config = {
    enabled: f.enabled,
    auto_enabled: f.auto_enabled,
    auto_analyze_image_messages: f.auto_analyze_image_messages,
    vision_engine: f.vision_engine,
    use_active_profile: f.use_active_profile,
    profile_id: f.profile_id.trim(),
    base_url: f.base_url.trim(),
    model: f.model.trim(),
    allow_empty_api_key: f.allow_empty_api_key,
    temperature: toNum(f.temperature, 0.2),
    max_tokens: toNum(f.max_tokens, 700),
    timeout_seconds: toNum(f.timeout_seconds, 45),
    cache_hours: toNum(f.cache_hours, 720),
    prompt: f.prompt.trim(),
  }
  if (!f.use_active_profile && !f.profile_id.trim()) {
    const key = f.api_key.trim()
    if (key) cfg.api_key = key
    else if (fb.api_key_configured) cfg.api_key_configured = true
  }
  return cfg
}

function validateImage(f: ImageForm, original: Config) {
  checkNumbers({
    温度: [f.temperature, 0, 2, true],
    最大令牌数: [f.max_tokens, 64, 8192],
    超时: [f.timeout_seconds, 3, 180],
    缓存: [f.cache_hours, 0, 8760],
  })
  if (f.use_active_profile || f.profile_id.trim() || f.vision_engine==='ocr') return
  const url = checkedHttpUrl(f.base_url.trim())
  if (url.search) throw new Error('模型接口地址不能包含查询参数')
  const previous = str(original.base_url).trim().replace(/\/+$/, '')
  if (
    original.api_key_configured &&
    f.base_url.trim().replace(/\/+$/, '') !== previous &&
    !f.api_key.trim()
  ) {
    throw new Error('更换接口地址请重新填写密钥，避免将原密钥提交给其他服务')
  }
}

function readerFormFrom(c: Config, web: boolean) {
  return {
    enabled: bool(c.enabled, true),
    auto_enabled: bool(c.auto_enabled, !web),
    fetch_title_enabled: bool(c.fetch_title_enabled, true),
    cache_hours: str(c.cache_hours, '168'),
    search_provider: str(c.search_provider, 'auto'),
    tavily_enabled: bool(c.tavily_enabled, true),
    tavily_search_depth: str(c.tavily_search_depth, 'advanced'),
    tavily_search_max_results: str(c.tavily_search_max_results, '5'),
    tavily_timeout_seconds: str(c.tavily_timeout_seconds, '25'),
    tavily_api_key: '',
  }
}

function readerConfig(f: ReturnType<typeof readerFormFrom>, web: boolean): Config {
  const common = { enabled: f.enabled, auto_enabled: f.auto_enabled }
  if (web) {
    checkNumbers({
      结果数量: [f.tavily_search_max_results, 1, 10],
      超时: [f.tavily_timeout_seconds, 5, 60],
    })
    return {
      ...common,
      search_provider: f.search_provider,
      tavily_enabled: f.tavily_enabled,
      tavily_search_depth: f.tavily_search_depth,
      tavily_search_max_results: Number(f.tavily_search_max_results),
      tavily_timeout_seconds: Number(f.tavily_timeout_seconds),
      ...(f.tavily_api_key.trim() ? { tavily_api_key: f.tavily_api_key.trim() } : {}),
    }
  }
  checkNumbers({ 缓存: [f.cache_hours, 0, 8760] })
  return { ...common, fetch_title_enabled: f.fetch_title_enabled, cache_hours: Number(f.cache_hours) }
}

function memeFormFrom(c: Config): MemeForm {
  return {
    enabled: bool(c.enabled, true),
    auto_enabled: bool(c.auto_enabled, true),
    probability: String(Number((num(c.probability, 0) * 100).toFixed(8))),
    default_keyword: str(c.default_keyword, '笑死'),
    api_url: str(c.api_url, MEME_DEFAULT_URL),
    page: String(num(c.page, 1)),
    num: String(num(c.num, 40)),
  }
}

function buildMemeConfig(f: MemeForm): Config {
  const pct = Math.min(100, Math.max(0, toNum(f.probability, 0)))
  return {
    enabled: f.enabled,
    auto_enabled: f.auto_enabled,
    probability: pct / 100,
    default_keyword: f.default_keyword.trim() || '笑死',
    api_url: f.api_url.trim() || MEME_DEFAULT_URL,
    page: toNum(f.page, 1),
    num: toNum(f.num, 40),
  }
}

function formatResult(r: unknown): string {
  if (!isRecord(r)) return typeof r === 'string' ? r : JSON.stringify(r ?? null, null, 2)
  const out = isRecord(r.output) ? r.output : null
  const candidates: unknown[] = [
    r.reply,
    r.reply_text,
    r.text,
    r.summary,
    r.result,
    r.title,
    out?.reply,
    out?.text,
    out?.summary,
    out?.description,
  ]
  const headline = candidates.find((v): v is string => typeof v === 'string' && v.trim() !== '')
  const body = JSON.stringify(maskSecrets(r), (key, value) => key === 'preview_data_url' ? undefined : value, 2)
  return headline ? `${headline.trim()}\n\n${body}` : body
}

function modelSummary(kind: 'models' | 'test', d: Config): string {
  const err = str(d.error) || (d.ok === false ? str(d.message) : '')
  if (err) return err
  const parts: string[] = []
  if (kind === 'models') parts.push(`返回 ${Array.isArray(d.models) ? d.models.length : 0} 个模型`)
  const msg = str(d.message) || str(d.reply) || str(d.content) || str(d.text)
  if (msg) parts.push(truncate(msg, 200))
  const ms = num(d.latency_ms ?? d.elapsed_ms, Number.NaN)
  if (Number.isFinite(ms)) parts.push(`${Math.round(ms)} ms`)
  return parts.join(' · ') || '接口已响应'
}

function downloadBase64(filename: string, b64: string): void {
  const bin = atob(b64)
  const bytes = new Uint8Array(bin.length)
  for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i)
  const url = URL.createObjectURL(new Blob([bytes], { type: 'application/zip' }))
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  document.body.appendChild(a)
  a.click()
  a.remove()
  window.setTimeout(() => URL.revokeObjectURL(url), 1500)
}

function readAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : '')
    reader.onerror = () => reject(new Error('读取文件失败'))
    reader.readAsDataURL(file)
  })
}

function readAsText(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : '')
    reader.onerror = () => reject(new Error('读取文件失败'))
    reader.readAsText(file)
  })
}

async function readImageUpload(file: File): Promise<ImageUpload> {
  if (
    !['image/jpeg', 'image/png', 'image/gif', 'image/webp'].includes(file.type.toLowerCase()) ||
    !file.size
  ) {
    throw new Error('请选择 PNG、JPEG、GIF 或 WebP 格式的有效图片')
  }
  if (file.size > MAX_UPLOAD_BYTES) throw new Error('图片不能超过 8 MB')
  const dataUrl = await readAsDataUrl(file)
  return { filename: file.name, mime_type: file.type, data: dataUrl }
}

function Switch({
  checked,
  onChange,
  label,
  hint,
  disabled,
}: {
  checked: boolean
  onChange: (v: boolean) => void
  label: string
  hint?: string
  disabled?: boolean
}) {
  return (
    <label className={`ss-switch${disabled ? ' disabled' : ''}`}>
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(e: ChangeEvent<HTMLInputElement>) => onChange(e.target.checked)}
      />
      <span className="ss-switch-track" aria-hidden="true">
        <span className="ss-switch-thumb" />
      </span>
      <span className="ss-switch-text">
        <span>{label}</span>
        {hint ? <small>{hint}</small> : null}
      </span>
    </label>
  )
}

function Field({
  label,
  hint,
  wide,
  children,
}: {
  label: string
  hint?: string
  wide?: boolean
  children: ReactNode
}) {
  return (
    <label className={`ss-field${wide ? ' wide' : ''}`}>
      <span className="ss-field-label">{label}</span>
      {children}
      {hint ? <small className="ss-field-hint">{hint}</small> : null}
    </label>
  )
}

export function SkillStudio({ notify }: { notify: Notify }) {
  const notifyRef = useRef<Notify>(notify)
  useEffect(() => {
    notifyRef.current = notify
  }, [notify])
  const say = useCallback((message: string, isError?: boolean) => {
    notifyRef.current(message, isError)
  }, [])

  const uid = useId()
  const modelListId = `${uid}-models`

  const [payload, setPayload] = useState<SkillsPayload>({})
  const [loaded, setLoaded] = useState(false)
  const [loading, setLoading] = useState(false)
  const [selectedId, setSelectedId] = useState('')
  const [busy, setBusy] = useState('')
  const [tab, setTab] = useState<Tab>('config')
  const [query, setQuery] = useState('')
  const [listFilter, setListFilter] = useState<ListFilter>('all')

  const [dirty, setDirty] = useState(false)
  const [imageForm, setImageForm] = useState<ImageForm>(() => imageFormFrom({}))
  const [memeForm, setMemeForm] = useState<MemeForm>(() => memeFormFrom({}))
  const [reader, setReader] = useState(() => readerFormFrom({}, false))
  const [profiles, setProfiles] = useState<{ id: string; name: string }[]>([])
  const [jsonText, setJsonText] = useState('{}')
  const [models, setModels] = useState<string[]>([])
  const [modelResult, setModelResult] = useState<ModelResultState | null>(null)
  const [exportInfo, setExportInfo] = useState<ExportInfo | null>(null)

  const [testSkillId, setTestSkillId] = useState('')
  const [testInput, setTestInput] = useState('')
  const [testMessageUid, setTestMessageUid] = useState('')
  const [articleCopy,setArticleCopy]=useState({article_title:'',article_account:'',article_text:''})
  const [chatUsername, setChatUsername] = useState('')
  const [chatDisplayName, setChatDisplayName] = useState('')
  const [imageFile, setImageFile] = useState<File | null>(null)
  const [localOnly,setLocalOnly]=useState(false)
  const [testPreview, setTestPreview] = useState('')
  const [testOutput, setTestOutput] = useState('')
  const imageFileRef = useRef<HTMLInputElement>(null)

  const [runFilter, setRunFilter] = useState<RunFilter>('all')

  const [importType, setImportType] = useState('skill_md')
  const [importName, setImportName] = useState('')
  const [importContent, setImportContent] = useState('')

  const mainRef = useRef<HTMLDivElement>(null)
  const dirtyRef = useRef(false)
  const lastIdRef = useRef('')

  useEffect(() => {
    dirtyRef.current = dirty
  }, [dirty])

  const skills = useMemo<Skill[]>(() => payload.skills ?? [], [payload])
  const runs = useMemo<SkillRun[]>(() => payload.runs ?? [], [payload])
  const skill = skills.find((s) => s.skill_id === selectedId)
  const kind: SkillKind = skill ? skillKind(skill.skill_id) : 'json'
  const testKind = skillKind(testSkillId)
  const testSkill = skills.find((s) => s.skill_id === testSkillId)
  const canSend = testKind === 'meme' && !!testSkill?.permissions?.includes('send_image')
  const testBlocked =
    !testSkill?.enabled ||
    testSkill?.config?.enabled === false ||
    (testSkill.source !== 'builtin' && !!testSkill.permissions?.includes('script_exec')) ||
    (testKind === 'meme' && !canSend)

  const nameById = useMemo(() => {
    const m = new Map<string, string>()
    for (const s of skills) m.set(s.skill_id, skillName(s))
    return m
  }, [skills])

  const stats = useMemo(
    () => ({
      total: skills.length,
      enabled: skills.filter((s) => s.enabled).length,
      custom: skills.filter((s) => s.source !== 'builtin').length,
      failed: runs.filter((r) => isFailed(r.status)).length,
    }),
    [skills, runs],
  )

  const filteredSkills = useMemo(() => {
    const q = query.trim().toLowerCase()
    return skills.filter((s) => {
      if (listFilter === 'enabled' && !s.enabled) return false
      if (listFilter === 'disabled' && s.enabled) return false
      if (listFilter === 'custom' && s.source === 'builtin') return false
      if (!q) return true
      return [s.skill_id, skillName(s), s.name ?? '', s.description ?? '', ...(s.triggers ?? [])].some((t) =>
        t.toLowerCase().includes(q),
      )
    })
  }, [skills, query, listFilter])

  const visibleRuns = useMemo(() => {
    return runs.filter((r) => {
      if (runFilter === 'failed') return isFailed(r.status)
      if (runFilter === 'current') return r.skill_id === selectedId
      return true
    })
  }, [runs, runFilter, selectedId])

  const loadSkills = useCallback(
    async (preferId?: string, fresh = true) => {
      setLoading(true)
      try {
        const data = await pageData<SkillsPayload>('/api/skills', fresh)
        const list = Array.isArray(data.skills) ? data.skills : []
        setPayload({ skills: list, runs: Array.isArray(data.runs) ? data.runs : [] })
        setSelectedId((prev) => {
          const want = preferId ?? prev
          return want && list.some((s) => s.skill_id === want) ? want : (list[0]?.skill_id ?? '')
        })
      } catch (e) {
        say(`加载技能失败：${errMsg(e)}`, true)
      } finally {
        setLoading(false)
        setLoaded(true)
      }
    },
    [say],
  )

  useEffect(() => {
    void loadSkills(new URLSearchParams(location.hash.split('?')[1]).get('skill') || undefined, false)
  }, [loadSkills])

  useEffect(() => {
    if (kind !== 'image') return
    let current = true
    pageData<{ profiles?: { id: string; name: string }[] }>('/v1/models')
      .then((data) => {
        if (current && Array.isArray(data.profiles)) setProfiles(data.profiles)
      })
      .catch(() => {
        if (current) setProfiles([])
      })
    return () => {
      current = false
    }
  }, [kind])

  const applyDrafts = (s: Skill, resetExtras: boolean) => {
    const cfg = s.config ?? {}
    setImageForm(imageFormFrom(cfg))
    setMemeForm(memeFormFrom(cfg))
    setReader(readerFormFrom(cfg, skillKind(s.skill_id) === 'web'))
    setJsonText(JSON.stringify(maskSecrets(cfg), null, 2))
    setDirty(false)
    dirtyRef.current = false
    if (resetExtras) {
      setModels([])
      setModelResult(null)
      setExportInfo(null)
    }
  }

  const configSig = skill ? `${skill.skill_id}\u0000${JSON.stringify(skill.config ?? {})}` : ''
  useEffect(() => {
    if (!skill) return
    const sameSkill = lastIdRef.current === skill.skill_id
    if (sameSkill && dirtyRef.current) return
    lastIdRef.current = skill.skill_id
    applyDrafts(skill, !sameSkill)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [configSig])

  useEffect(() => {
    if (selectedId) setTestSkillId(selectedId)
  }, [selectedId])

  useEffect(() => {
    setTestPreview('')
    setTestOutput('')
    setLocalOnly(false)
    setTestMessageUid('')
    setArticleCopy({article_title:'',article_account:'',article_text:''})
    setTestInput('')
    setChatUsername('')
    setChatDisplayName('')
    setImageFile(null)
    if (imageFileRef.current) imageFileRef.current.value = ''
  }, [testSkillId])

  const markDirty = () => {
    dirtyRef.current = true
    setDirty(true)
  }

  const setImg = <K extends keyof ImageForm>(key: K, value: ImageForm[K]) => {
    setImageForm((p) => ({
      ...p,
      [key]: value,
      ...(['base_url', 'use_active_profile', 'profile_id'].includes(key) ? { api_key: '' } : {}),
    }))
    if (['base_url', 'use_active_profile', 'profile_id'].includes(key)) setModels([])
    setModelResult(null)
    markDirty()
  }

  const setMeme = <K extends keyof MemeForm>(key: K, value: MemeForm[K]) => {
    setMemeForm((p) => ({ ...p, [key]: value }))
    markDirty()
  }

  const selectSkill = (id: string) => {
    if (id === selectedId) return
    if (dirty && !window.confirm('当前技能配置尚未保存，确定放弃修改并切换？')) return
    setDirty(false)
    dirtyRef.current = false
    setSelectedId(id)
    if (tab === 'import') setTab('config')
    if (window.matchMedia('(max-width: 760px)').matches) {
      window.setTimeout(() => mainRef.current?.scrollIntoView({ behavior: 'smooth', block: 'start' }), 30)
    }
  }

  const buildConfig = (s: Skill): Config | null => {
    const fb = s.config ?? {}
    const k = skillKind(s.skill_id)
    try {
      if (k === 'image') {
        validateImage(imageForm, fb)
        return patchFor(buildImageConfig(imageForm, fb), buildImageConfig(imageFormFrom(fb), fb))
      }
      if (k === 'meme') {
        checkNumbers({
          概率: [memeForm.probability, 0, 100, true],
          页码: [memeForm.page, 1, 99],
          候选数量: [memeForm.num, 1, 80],
        })
        if (memeForm.api_url.trim() !== str(fb.api_url)) checkedHttpUrl(memeForm.api_url.trim())
        return patchFor(buildMemeConfig(memeForm), buildMemeConfig(memeFormFrom(fb)))
      }
      if (k === 'web' || k === 'article') {
        const web = k === 'web'
        return patchFor(readerConfig(reader, web), readerConfig(readerFormFrom(fb, web), web))
      }
      const parsed: unknown = JSON.parse(jsonText.trim() || '{}')
      if (!isRecord(parsed)) throw new Error('顶层必须是 JSON 对象')
      const restored = restoreSecrets(parsed, fb)
      return isRecord(restored) ? patchFor(restored, fb) : {}
    } catch (e) {
      say(errMsg(e), true)
      return null
    }
  }

  const toggleSkill = async (s: Skill) => {
    const next = !s.enabled
    setBusy(`toggle:${s.skill_id}`)
    try {
      await api('/api/skills/enable', { skill_id: s.skill_id, enabled: next })
      say(`「${skillName(s)}」已${next ? '启用' : '禁用'}`)
      await loadSkills()
    } catch (e) {
      say(`切换失败：${errMsg(e)}`, true)
    } finally {
      setBusy('')
    }
  }

  const saveConfig = async () => {
    if (!skill || !dirty || busy || loading) return
    const config = buildConfig(skill)
    if (!config) return
    if (!Object.keys(config).length) {
      applyDrafts(skill, false)
      return say('配置没有变化')
    }
    if (
      kind === 'image' &&
      skill.config?.api_key_configured &&
      (imageForm.use_active_profile || imageForm.profile_id.trim()) &&
      !window.confirm('切换到已保存的模型配置后，独立的识图密钥将被清除。确定保存？')
    )
      return
    if (
      config.auto_analyze_image_messages === true &&
      !window.confirm('后台将把已授权群聊的图片交给识图模型分析，可能产生费用。确定开启？')
    )
      return
    setBusy('save')
    try {
      const result = await api<{ skill?: Skill }>('/api/skills/config', { skill_id: skill.skill_id, config })
      if (result.skill?.skill_id === skill.skill_id) applyDrafts(result.skill, false)
      else {
        setDirty(false)
        dirtyRef.current = false
        setImageForm((p) => ({ ...p, api_key: '' }))
        setReader((p) => ({ ...p, tavily_api_key: '' }))
      }
      say('配置已保存')
      await loadSkills()
    } catch (e) {
      say(`保存失败：${errMsg(e)}`, true)
    } finally {
      setBusy('')
    }
  }

  const exportSkill = async () => {
    if (!skill) return
    setBusy('export')
    try {
      const res = await api<Config>('/api/skills/export', { skill_id: skill.skill_id })
      const base64 = str(res.zip_base64)
      if (!base64) throw new Error('导出结果为空')
      const filename = str(res.filename) || `${skill.skill_id}.zip`
      setExportInfo({ skillId: skill.skill_id, filename, base64 })
      downloadBase64(filename, base64)
      say(`已导出 ${filename}`)
    } catch (e) {
      say(`导出失败：${errMsg(e)}`, true)
    } finally {
      setBusy('')
    }
  }

  const deleteSkill = async () => {
    if (!skill || skill.source === 'builtin') return
    const ok = window.confirm(
      `确定删除技能「${skillName(skill)}」？\n\n该技能的文件与配置将被移除，此操作无法撤销。`,
    )
    if (!ok) return
    setBusy('delete')
    try {
      await api('/api/skills/delete', { skill_id: skill.skill_id, confirm_action: true })
      setDirty(false)
      dirtyRef.current = false
      say(`已删除「${skillName(skill)}」`)
      await loadSkills()
    } catch (e) {
      say(`删除失败：${errMsg(e)}`, true)
    } finally {
      setBusy('')
    }
  }

  const discardDraft = () => {
    if (!skill) return
    if (!window.confirm('放弃所有未保存的修改？')) return
    applyDrafts(skill, false)
  }

  const fetchModels = async () => {
    if (!skill) return
    setBusy('models')
    try {
      validateImage(imageForm, skill.config ?? {})
      const res = await api<Config>('/api/skills/image-understanding/models', {
        config: buildImageConfig(imageForm, skill.config ?? {}),
      })
      const list = Array.isArray(res.models)
        ? res.models
            .map((m: unknown) => (typeof m === 'string' ? m : isRecord(m) ? str(m.id) : ''))
            .filter((m: string) => m !== '')
        : []
      setModels(list)
      setModelResult({ kind: 'models', data: res })
    } catch (e) {
      const p = errPayload(e)
      setModelResult({ kind: 'models', data: p ? { ...p, ok: false } : { ok: false, error: errMsg(e) } })
    } finally {
      setBusy('')
    }
  }

  const testModel = async () => {
    if (!skill) return
    setBusy('test-model')
    try {
      validateImage(imageForm, skill.config ?? {})
      const res = await api<Config>('/api/skills/image-understanding/test-model', {
        config: buildImageConfig(imageForm, skill.config ?? {}),
      })
      setModelResult({ kind: 'test', data: res })
    } catch (e) {
      const p = errPayload(e)
      setModelResult({ kind: 'test', data: p ? { ...p, ok: false } : { ok: false, error: errMsg(e) } })
    } finally {
      setBusy('')
    }
  }

  const runTest = async (send: boolean) => {
    const target = skills.find((s) => s.skill_id === testSkillId)
    if (!target) {
      say('请选择要测试的技能', true)
      return
    }
    if (busy || loading || testBlocked || (send && !canSend)) return
    const text = testInput.trim()
    const chatName = chatDisplayName.trim()
    if (testKind === 'image' && !imageFile && !testMessageUid.trim())
      return say('请上传图片或提供图片消息 UID', true)
    if (testKind === 'image' && !imageFile && !chatUsername.trim()) return say('按消息识图时请填写所属群标识', true)
    if (testKind === 'web' && !text) return say('请输入搜索关键词', true)
    const pasted=testKind==='article' && Object.values(articleCopy).some(item=>item.trim())
    if (testKind === 'article' && !pasted) {
      try {
        if (checkedHttpUrl(text).hostname !== 'mp.weixin.qq.com') throw new Error()
      } catch {
        return say('请粘贴完整的微信公众号文章链接', true)
      }
    }
    if (send) {
      if (!chatUsername.trim() || !chatName) {
        return say('请填写目标会话的标识和显示名以供核对', true)
      }
      if (
        !window.confirm(
          `确认向「${chatName}」（${chatUsername.trim()}）发送一张表情图片？\n\n将按「${text || '默认关键词'}」重新选图，可能与试运行结果不同。`,
        )
      )
        return
    }
    const body: Config = {
      skill_id: target.skill_id,
      send,
      confirm_action: send,
      text: pasted ? '' : text,
      ...(testKind === 'web' ? { query: text } : {}),
      ...(testKind === 'article' ? (pasted ? articleCopy : { url: text }) : {}),
      ...(testKind === 'meme' ? { keyword: text, ...(localOnly?{local_only:true}:{}) } : {}),
      ...(testKind === 'image' && !imageFile ? { message_uid: testMessageUid.trim(), chat_username:chatUsername.trim() } : {}),
      ...(testKind === 'json' ? { input: { text } } : {}),
      ...(send ? { chat_username: chatUsername.trim(), chat_display_name: chatName } : {}),
    }
    setBusy(send ? 'send' : 'test')
    setTestPreview('')
    setTestOutput('运行中…')
    try {
      if (skillKind(target.skill_id) === 'image' && imageFile) {
        body.image_upload = await readImageUpload(imageFile)
      }
      const result = await api<unknown>(send ? '/api/skills/run' : '/api/skills/test', body)
      const preview = isRecord(result) ? str(result.preview_data_url) || (isRecord(result.output) ? str(result.output.preview_data_url) : '') : ''
      if (preview.startsWith('data:image/png;base64,')) setTestPreview(preview)
      setTestOutput(formatResult(result))
      if (isRecord(result) && result.ok === false) {
        say(str(result.error) || '技能执行失败，请查看运行记录',true)
        await loadSkills()
        return
      }
      if (send && (!isRecord(result) || result.sent !== true)) {
        say('未收到发送确认，请先在微信核对，避免重复发送', true)
      } else {
        say(send ? '已向微信提交图片' : '试运行完成')
      }
      await loadSkills()
    } catch (e) {
      const p = errPayload(e)
      const message = send ? `未能确认投递，请先核对微信。${errMsg(e)}` : `运行失败 · ${errMsg(e)}`
      setTestOutput(p ? formatResult(p) : message)
      await loadSkills()
      say(message, true)
    } finally {
      setBusy('')
    }
  }

  const copyOutput = async () => {
    if (!testOutput) return
    try {
      await navigator.clipboard.writeText(testOutput)
      say('已复制输出')
    } catch {
      say('复制失败，请手动选择文本', true)
    }
  }

  const onImageFile = (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0] ?? null
    if (file && file.size > MAX_UPLOAD_BYTES) {
      say('图片不能超过 8 MB', true)
      e.target.value = ''
      setImageFile(null)
      return
    }
    setImageFile(file)
  }

  const clearImageFile = () => {
    setImageFile(null)
    if (imageFileRef.current) imageFileRef.current.value = ''
  }

  const onImportFile = async (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0]
    e.target.value = ''
    if (!file) return
    if (file.size > MAX_UPLOAD_BYTES) return say('导入文件不能超过 8 MB', true)
    try {
      const lower = file.name.toLowerCase()
      if (lower.endsWith('.zip')) {
        const dataUrl = await readAsDataUrl(file)
        setImportContent(dataUrl.slice(dataUrl.indexOf(',') + 1))
        setImportType('zip_base64')
      } else {
        setImportContent(await readAsText(file))
        setImportType(
          /\.ya?ml$/.test(lower) ? 'openapi_yaml' : lower.endsWith('.json') ? 'openapi_json' : 'skill_md',
        )
      }
      if (!importName.trim()) setImportName(file.name.replace(/\.[^.]+$/, ''))
      say(`已载入 ${file.name}`)
    } catch (err) {
      say(errMsg(err), true)
    }
  }

  const submitImport = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault()
    if (!importContent.trim()) {
      say('请粘贴或选择要导入的内容', true)
      return
    }
    if (dirty && !window.confirm('导入后将切换到新技能，放弃当前尚未保存的配置？')) return
    if (
      !window.confirm(
        '确认安装来自可信来源的技能？同名导入可能替换已有内容。新技能默认停用，当前服务禁止直接执行第三方脚本。',
      )
    )
      return
    setBusy('import')
    try {
      const res = await api<{ skill?: Skill }>('/api/skills/import', {
        source_type: importType,
        name: importName.trim(),
        content: importContent,
      })
      setImportContent('')
      setImportName('')
      setDirty(false)
      dirtyRef.current = false
      say(`导入成功${res.skill ? `：${skillName(res.skill)}` : ''}`)
      await loadSkills(res.skill?.skill_id)
      setTab('config')
    } catch (err) {
      say(`导入失败：${errMsg(err)}`, true)
    } finally {
      setBusy('')
    }
  }

  const spin = (key: string, icon: ReactNode): ReactNode =>
    busy === key ? <LoaderCircle size={15} className="ss-spin" aria-hidden="true" /> : icon

  const locked = busy !== '' || loading
  const apiKeyConfigured = Boolean(skill?.config?.api_key_configured)
  const usesProfile = imageForm.use_active_profile || !!imageForm.profile_id.trim()

  const renderImageConfig = () => (
    <section className="ss-section">
      <h3>
        <ImageIcon size={15} aria-hidden="true" /> 图片理解配置
      </h3>
      <Field label="图片处理方式" hint="本地 OCR 仅提取中英文文字，图片留在飞牛。理解场景和物体需配置视觉模型。">
        <select value={imageForm.vision_engine} onChange={e=>setImg('vision_engine',e.target.value)}>
          <option value="auto">自动选择 · 未配置视觉服务时用本地 OCR</option>
          <option value="ocr">仅使用本地 OCR</option>
          <option value="remote">使用下方视觉模型</option>
        </select>
      </Field>
      <div className="ss-switches">
        <Switch checked={imageForm.enabled} label="启用识图能力" onChange={(v) => setImg('enabled', v)} />
        <Switch
          checked={imageForm.auto_enabled}
          label="允许自动触发"
          onChange={(v) => setImg('auto_enabled', v)}
        />
        <Switch
          checked={imageForm.auto_analyze_image_messages}
          label="自动分析图片消息"
          hint={`需要启用自动触发，仅处理已授权的 ${Array.isArray(skill?.config?.auto_analyze_chats) ? skill.config.auto_analyze_chats.length : 0} 个群聊`}
          onChange={(v) => setImg('auto_analyze_image_messages', v)}
        />
        <Switch
          checked={imageForm.use_active_profile}
          label="使用当前激活的模型配置"
          hint="开启后沿用当前模型、地址和密钥"
          onChange={(v) => setImg('use_active_profile', v)}
        />
        <Switch
          disabled={usesProfile}
          checked={imageForm.allow_empty_api_key}
          label="允许空 API Key"
          hint="适用于本地模型服务"
          onChange={(v) => setImg('allow_empty_api_key', v)}
        />
      </div>
      <div className="ss-grid">
        <Field label="已保存的模型" hint="选择模型可沿用其接口地址和密钥">
          <select
            value={imageForm.profile_id}
            disabled={imageForm.use_active_profile}
            onChange={(e) => setImg('profile_id', e.target.value)}
          >
            <option value="">使用独立接口</option>
            {imageForm.profile_id && !profiles.some((p) => p.id === imageForm.profile_id) && (
              <option value={imageForm.profile_id}>{imageForm.profile_id}（待核对）</option>
            )}
            {profiles.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name || p.id}
              </option>
            ))}
          </select>
        </Field>
        <Field label="接口地址 Base URL">
          <input
            disabled={usesProfile}
            value={imageForm.base_url}
            placeholder="https://…/v1"
            inputMode="url"
            spellCheck={false}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setImg('base_url', e.target.value)}
          />
        </Field>
        <Field label="模型" wide>
          <input
            disabled={imageForm.use_active_profile}
            value={imageForm.model}
            list={modelListId}
            placeholder="例如 gpt-4o-mini / qwen-vl"
            spellCheck={false}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setImg('model', e.target.value)}
          />
          <datalist id={modelListId}>
            {models.map((m) => (
              <option key={m} value={m} />
            ))}
          </datalist>
        </Field>
        <Field
          label="API Key"
          wide
          hint={
            usesProfile
              ? '沿用所选模型的密钥'
              : apiKeyConfigured
                ? '已配置，保留原地址时留空沿用原密钥'
                : '仅用于独立识图接口'
          }
        >
          <span className="ss-secret">
            <KeyRound size={14} aria-hidden="true" />
            <input
              type="password"
              autoComplete="new-password"
              disabled={usesProfile}
              value={imageForm.api_key}
              placeholder={apiKeyConfigured ? '已配置（留空保持不变）' : '未配置'}
              onChange={(e: ChangeEvent<HTMLInputElement>) => setImg('api_key', e.target.value)}
            />
            {apiKeyConfigured ? <span className="ss-tag ok">已配置</span> : null}
          </span>
        </Field>
        <Field label="Temperature">
          <input
            type="number"
            step="0.1"
            min="0"
            max="2"
            inputMode="decimal"
            value={imageForm.temperature}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setImg('temperature', e.target.value)}
          />
        </Field>
        <Field label="最大 Tokens">
          <input
            type="number"
            min="64"
            max="8192"
            inputMode="numeric"
            value={imageForm.max_tokens}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setImg('max_tokens', e.target.value)}
          />
        </Field>
        <Field label="超时（秒）">
          <input
            type="number"
            min="3"
            max="180"
            inputMode="numeric"
            value={imageForm.timeout_seconds}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setImg('timeout_seconds', e.target.value)}
          />
        </Field>
        <Field label="缓存（小时）">
          <input
            type="number"
            min="0"
            max="8760"
            inputMode="numeric"
            value={imageForm.cache_hours}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setImg('cache_hours', e.target.value)}
          />
        </Field>
        <Field label="识图提示词" wide>
          <textarea
            rows={4}
            maxLength={3000}
            value={imageForm.prompt}
            placeholder="描述图片内容，提取文字与关键信息…"
            onChange={(e: ChangeEvent<HTMLTextAreaElement>) => setImg('prompt', e.target.value)}
          />
        </Field>
      </div>
      <div className="ss-inline-actions">
        <button className="btn" type="button" disabled={locked} onClick={() => void fetchModels()}>
          {spin('models', <ListChecks size={15} aria-hidden="true" />)}
          {busy === 'models' ? '获取中' : '获取模型列表'}
        </button>
        <button className="btn" type="button" disabled={locked} onClick={() => void testModel()}>
          {spin('test-model', <Wifi size={15} aria-hidden="true" />)}
          {busy === 'test-model' ? '检测中' : '测试视觉模型通断'}
        </button>
        <span className="ss-hint">连通测试只验证文字请求。请在测试页上传图片验证识图能力。</span>
      </div>
      {models.length > 0 ? (
        <div className="ss-chips" role="list">
          {models.map((m) => (
            <button
              key={m}
              type="button"
              role="listitem"
              className={`ss-chip${imageForm.model === m ? ' active' : ''}`}
              disabled={locked || imageForm.use_active_profile}
              onClick={() => setImg('model', m)}
            >
              {m}
            </button>
          ))}
        </div>
      ) : null}
      {modelResult ? renderModelResult(modelResult) : null}
      <details className="ss-details">
        <summary>配置 JSON 预览（密钥已隐藏）</summary>
        <pre>{JSON.stringify(maskSecrets(buildImageConfig(imageForm, skill?.config ?? {})), null, 2)}</pre>
      </details>
    </section>
  )

  const renderModelResult = (r: ModelResultState) => {
    const ok = r.data.ok !== false && !r.data.error
    return (
      <div className={`ss-result ${ok ? 'good' : 'bad'}`} role="status">
        {ok ? <CircleCheck size={16} aria-hidden="true" /> : <CircleX size={16} aria-hidden="true" />}
        <div>
          <strong>
            {r.kind === 'models' ? '模型列表' : '连通测试'}：{ok ? '成功' : '失败'}
          </strong>
          <p>
            {r.kind === 'models' && ok && models.length === 0
              ? '接口连通，但未返回模型列表'
              : modelSummary(r.kind, r.data)}
          </p>
        </div>
      </div>
    )
  }

  const renderMemeConfig = () => (
    <section className="ss-section">
      <h3>
        <Smile size={15} aria-hidden="true" /> 表情包配置
      </h3>
      <div className="ss-switches">
        <Switch checked={memeForm.enabled} label="启用表情包" onChange={(v) => setMeme('enabled', v)} />
        <Switch
          checked={memeForm.auto_enabled}
          label="自动跟随回复发送"
          hint="文字回复确认后按设置尝试附带本地表情。未确认当前会话时跳过"
          onChange={(v) => setMeme('auto_enabled', v)}
        />
      </div>
      <div className="ss-grid">
        <Field label={`触发概率 ${toNum(memeForm.probability, 0)}%`} wide>
          <span className="ss-range">
            <input
              type="range"
              min="0"
              max="100"
              step="1"
              value={toNum(memeForm.probability, 0)}
              onChange={(e: ChangeEvent<HTMLInputElement>) => setMeme('probability', e.target.value)}
            />
            <input
              type="number"
              min="0"
              max="100"
              inputMode="numeric"
              value={memeForm.probability}
              onChange={(e: ChangeEvent<HTMLInputElement>) => setMeme('probability', e.target.value)}
            />
          </span>
        </Field>
        <Field label="默认关键词">
          <input
            maxLength={24}
            value={memeForm.default_keyword}
            placeholder="笑死"
            onChange={(e: ChangeEvent<HTMLInputElement>) => setMeme('default_keyword', e.target.value)}
          />
        </Field>
        <Field label="接口地址">
          <input
            value={memeForm.api_url}
            placeholder={MEME_DEFAULT_URL}
            inputMode="url"
            spellCheck={false}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setMeme('api_url', e.target.value)}
          />
        </Field>
        <Field label="页码">
          <input
            type="number"
            min="1"
            max="99"
            inputMode="numeric"
            value={memeForm.page}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setMeme('page', e.target.value)}
          />
        </Field>
        <Field label="每次候选数量">
          <input
            type="number"
            min="1"
            max="80"
            inputMode="numeric"
            value={memeForm.num}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setMeme('num', e.target.value)}
          />
        </Field>
      </div>
      <details className="ss-details">
        <summary>配置 JSON 预览</summary>
        <pre>{JSON.stringify(maskSecrets(buildMemeConfig(memeForm)), null, 2)}</pre>
      </details>
    </section>
  )

  const renderReaderConfig = () => {
    const web = kind === 'web'
    const update = <K extends keyof typeof reader>(key: K, value: (typeof reader)[K]) => {
      setReader((prev) => ({ ...prev, [key]: value }))
      markDirty()
    }
    return (
      <section className="ss-section">
        <h3>
          {web ? <Globe size={15} /> : <FileText size={15} />} {web ? '联网搜索配置' : '公众号文章识别配置'}
        </h3>
        <div className="ss-switches">
          <Switch
            checked={reader.enabled}
            label={web ? '启用联网搜索' : '启用文章识别'}
            onChange={(v) => update('enabled', v)}
          />
          <Switch
            checked={reader.auto_enabled}
            label="允许自动触发"
            hint="只在明确点名本账号并提出相关请求时触发"
            onChange={(v) => update('auto_enabled', v)}
          />
          {web ? (
            <Switch
              checked={reader.tavily_enabled}
              label="允许使用 Tavily"
              hint="搜索失败时不会生成替代结果"
              onChange={(v) => update('tavily_enabled', v)}
            />
          ) : (
            <Switch
              checked={reader.fetch_title_enabled}
              label="联网补全标题"
              hint="仅提取文章标题、来源和链接"
              onChange={(v) => update('fetch_title_enabled', v)}
            />
          )}
        </div>
        <div className="ss-grid">
          {web ? (
            <>
              <Field label="搜索来源" hint="自动模式有密钥时使用 Tavily，否则使用必应。只将明确要求搜索的关键词提交给所选服务。" wide>
                <select value={reader.search_provider} onChange={e=>update('search_provider',e.target.value)}>
                  <option value="auto">自动选择</option>
                  <option value="bing">必应 RSS · 无需密钥</option>
                  <option value="tavily">Tavily · 需要密钥</option>
                </select>
              </Field>
              <Field
                label="Tavily API Key"
                wide
                hint={
                  skill?.config?.tavily_api_key_configured
                    ? '已配置，留空沿用原密钥'
                    : '未单独配置时使用服务端环境变量'
                }
              >
                <input
                  type="password"
                  autoComplete="new-password"
                  value={reader.tavily_api_key}
                  placeholder={skill?.config?.tavily_api_key_configured ? '已配置' : '填写 Tavily 密钥'}
                  onChange={(e) => update('tavily_api_key', e.target.value)}
                />
              </Field>
              <Field label="搜索深度">
                <select
                  value={reader.tavily_search_depth}
                  onChange={(e) => update('tavily_search_depth', e.target.value)}
                >
                  <option value="basic">基础</option>
                  <option value="advanced">深入</option>
                </select>
              </Field>
              <Field label="结果数量" hint="1–10 条">
                <input
                  type="number"
                  min="1"
                  max="10"
                  value={reader.tavily_search_max_results}
                  onChange={(e) => update('tavily_search_max_results', e.target.value)}
                />
              </Field>
              <Field label="搜索超时（秒）" hint="5–60 秒">
                <input
                  type="number"
                  min="5"
                  max="60"
                  value={reader.tavily_timeout_seconds}
                  onChange={(e) => update('tavily_timeout_seconds', e.target.value)}
                />
              </Field>
            </>
          ) : (
            <Field label="缓存时长（小时）" hint="0–8760 小时">
              <input
                type="number"
                min="0"
                max="8760"
                value={reader.cache_hours}
                onChange={(e) => update('cache_hours', e.target.value)}
              />
            </Field>
          )}
        </div>
      </section>
    )
  }

  const renderJsonConfig = () => (
    <section className="ss-section">
      <h3>
        <Settings2 size={15} aria-hidden="true" /> 配置 JSON
      </h3>
      <textarea
        className="ss-code"
        rows={9}
        spellCheck={false}
        value={jsonText}
        onChange={(e: ChangeEvent<HTMLTextAreaElement>) => {
          setJsonText(e.target.value)
          markDirty()
        }}
      />
      <p className="ss-hint">
        <ShieldCheck size={13} aria-hidden="true" />{' '}
        仅合并已填写的字段。服务端隐藏的密钥会保留，请勿在这里粘贴明文凭据。
      </p>
    </section>
  )

  const renderConfigTab = () => {
    if (!skill) {
      return (
        <div className="ss-empty">
          <Puzzle size={28} aria-hidden="true" />
          <p>{loaded ? '选择一个技能查看详情' : '加载中…'}</p>
        </div>
      )
    }
    const triggers = skill.triggers ?? []
    const perms = skill.permissions ?? []
    return (
      <div className="ss-config">
        <section className="ss-meta">
          <p className="ss-desc">{skill.description || '暂无描述'}</p>
          <div className="ss-tagrow">
            <span className="ss-label">
              <Sparkles size={13} aria-hidden="true" /> 触发词
            </span>
            {triggers.length ? (
              triggers.map((t) => (
                <span key={t} className="ss-tag topic">
                  {t}
                </span>
              ))
            ) : (
              <span className="ss-muted">暂无</span>
            )}
          </div>
          <div className="ss-tagrow">
            <span className="ss-label">
              <ShieldCheck size={13} aria-hidden="true" /> 权限
            </span>
            {perms.length ? (
              perms.map((p) => (
                <span key={p} className={`ss-tag ${p === 'script_exec' ? 'risk' : 'perm'}`}>
                  {p === 'script_exec' ? <ShieldAlert size={11} aria-hidden="true" /> : null}
                  {permissionLabel(p)}
                </span>
              ))
            ) : (
              <span className="ss-muted">暂无</span>
            )}
          </div>
        </section>

        <fieldset className="ss-editor" disabled={locked}>
          {kind === 'image'
            ? renderImageConfig()
            : kind === 'meme'
              ? renderMemeConfig()
              : kind === 'article' || kind === 'web'
                ? renderReaderConfig()
                : renderJsonConfig()}
        </fieldset>

        {exportInfo && exportInfo.skillId === skill.skill_id ? (
          <div className="ss-export">
            <Boxes size={16} aria-hidden="true" />
            <div>
              <strong>{exportInfo.filename}</strong>
              <small>
                约 {Math.max(1, Math.round((exportInfo.base64.length * 3) / 4 / 1024))} KB ·
                导出包可能包含配置，请勿外传
              </small>
            </div>
            <button
              className="btn sm"
              type="button"
              onClick={() => downloadBase64(exportInfo.filename, exportInfo.base64)}
            >
              <Download size={14} aria-hidden="true" /> 下载
            </button>
            <button
              className="btn sm ghost"
              type="button"
              aria-label="关闭导出提示"
              onClick={() => setExportInfo(null)}
            >
              <X size={14} aria-hidden="true" />
            </button>
          </div>
        ) : null}

        <div className="ss-actions">
          {dirty ? (
            <span className="ss-dirty">
              <TriangleAlert size={13} aria-hidden="true" /> 未保存
            </span>
          ) : null}
          <button className="btn" type="button" disabled={locked} onClick={() => void toggleSkill(skill)}>
            {spin(`toggle:${skill.skill_id}`, <Power size={15} aria-hidden="true" />)}
            {skill.enabled ? '禁用' : '启用'}
          </button>
          <button
            className="btn primary"
            type="button"
            disabled={locked || !dirty}
            onClick={() => void saveConfig()}
          >
            {spin('save', <Save size={15} aria-hidden="true" />)}保存配置
          </button>
          <button className="btn" type="button" disabled={locked} onClick={() => void exportSkill()}>
            {spin('export', <Download size={15} aria-hidden="true" />)}导出
          </button>
          {dirty ? (
            <button className="btn ghost" type="button" disabled={locked} onClick={discardDraft}>
              <X size={15} aria-hidden="true" />
              撤销
            </button>
          ) : null}
          {skill.source !== 'builtin' ? (
            <button className="btn danger" type="button" disabled={locked} onClick={() => void deleteSkill()}>
              {spin('delete', <Trash2 size={15} aria-hidden="true" />)}删除
            </button>
          ) : null}
        </div>
      </div>
    )
  }

  const testPlaceholder =
    testKind === 'image'
      ? '可填写看图要求，需提供消息 UID 或上传图片'
      : testKind === 'meme'
        ? '表情关键词，如笑死'
        : testKind === 'article'
          ? '微信公众号文章链接 https://mp.weixin.qq.com/…'
          : testKind === 'web'
            ? '输入要搜索的关键词'
            : '输入测试文本'

  const renderTestTab = () => (
    <form
      className="ss-test"
      onSubmit={(e: FormEvent<HTMLFormElement>) => {
        e.preventDefault()
        void runTest(false)
      }}
    >
      <p className="ss-hint">
        {testBlocked
          ? '技能处于停用状态或缺少所需权限，请先核对配置。'
          : '试运行使用已保存的配置，可能将输入交给外部服务或模型，不会发送微信消息。'}
      </p>
      <fieldset className="ss-editor ss-grid" disabled={locked}>
        <Field label="测试技能" wide>
          <select
            value={testSkillId}
            onChange={(e: ChangeEvent<HTMLSelectElement>) => setTestSkillId(e.target.value)}
          >
            {skills.length === 0 ? <option value="">暂无技能</option> : null}
            {skills.map((s) => (
              <option key={s.skill_id} value={s.skill_id}>
                {skillName(s)}
                {s.enabled ? '' : '（已禁用）'}
              </option>
            ))}
          </select>
        </Field>
        {testKind==='meme' && (
          <Switch label="只在本地生成" checked={localOnly} onChange={setLocalOnly} hint="不向表情接口提交关键词。"/>
        )}
        {testKind==='article' && (
          <details className="ss-field wide">
            <summary>微信要求验证时，可粘贴正文在本地提取</summary>
            <p className="ss-hint">填写下方任一项后，试运行只处理粘贴内容，忽略链接。摘要为开头节选。</p>
            <label>文章标题<input value={articleCopy.article_title} maxLength={256} onChange={e=>setArticleCopy({...articleCopy,article_title:e.target.value})}/></label>
            <label>公众号名称<input value={articleCopy.article_account} maxLength={128} onChange={e=>setArticleCopy({...articleCopy,article_account:e.target.value})}/></label>
            <label>文章正文<textarea rows={4} value={articleCopy.article_text} maxLength={20000} onChange={e=>setArticleCopy({...articleCopy,article_text:e.target.value})}/></label>
          </details>
        )}
        <Field label="输入" wide>
          <textarea
            rows={3}
            value={testInput}
            placeholder={testPlaceholder}
            onChange={(e: ChangeEvent<HTMLTextAreaElement>) => setTestInput(e.target.value)}
          />
        </Field>
        {testKind === 'image' && (
          <>
          <Field label="图片所属群标识" hint="使用消息 UID 时请填照片库里的群标识">
            <input disabled={!!imageFile} value={chatUsername} onChange={e=>setChatUsername(e.target.value)} />
          </Field>
          <Field label="图片消息 UID" hint="已上传图片时无需填写">
            <input
              disabled={!!imageFile}
              value={testMessageUid}
              spellCheck={false}
              placeholder="针对某条消息运行"
              onChange={(e: ChangeEvent<HTMLInputElement>) => setTestMessageUid(e.target.value)}
            />
          </Field></>
        )}
        {testKind === 'image' ? (
          <Field
            label="上传图片（可选）"
            hint={
              imageFile
                ? `${imageFile.name} · ${Math.round(imageFile.size / 1024)} KB`
                : '最大 8 MB，优先于消息 UID'
            }
          >
            <span className="ss-file-row">
              <input
                ref={imageFileRef}
                type="file"
                accept="image/png,image/jpeg,image/gif,image/webp"
                onChange={onImageFile}
              />
              {imageFile ? (
                <button className="btn sm ghost" type="button" aria-label="移除图片" onClick={clearImageFile}>
                  <X size={14} aria-hidden="true" />
                </button>
              ) : null}
            </span>
          </Field>
        ) : null}
        {canSend && (
          <>
            <Field label="目标会话标识" hint="仅发送表情图片时需要">
              <input
                value={chatUsername}
                spellCheck={false}
                placeholder="wxid_… 或 …@chatroom"
                onChange={(e: ChangeEvent<HTMLInputElement>) => setChatUsername(e.target.value)}
              />
            </Field>
            <Field label="目标会话显示名" hint="请核对发往的群名或联系人">
              <input
                value={chatDisplayName}
                placeholder="仅发送时需要"
                onChange={(e: ChangeEvent<HTMLInputElement>) => setChatDisplayName(e.target.value)}
              />
            </Field>
          </>
        )}
      </fieldset>
      <div className="ss-inline-actions">
        <button className="btn primary" type="submit" disabled={locked || testBlocked}>
          {spin('test', <FlaskConical size={15} aria-hidden="true" />)}试运行（不发送）
        </button>
        {canSend && (
          <button
            className="btn warn"
            type="button"
            disabled={locked || testBlocked || !chatUsername.trim() || !chatDisplayName.trim()}
            onClick={() => void runTest(true)}
          >
            {spin('send', <Send size={15} aria-hidden="true" />)}运行并发送
          </button>
        )}
      </div>
      <div className="ss-output">
        <div className="ss-output-head">
          <span>输出</span>
          <button
            className="btn sm ghost"
            type="button"
            disabled={!testOutput}
            onClick={() => void copyOutput()}
          >
            <Copy size={13} aria-hidden="true" /> 复制
          </button>
        </div>
        {testPreview && <img src={testPreview} alt="本地表情预览" className="ss-preview" />}
        <pre aria-live="polite">{testOutput || '尚未运行。试运行不会向任何会话发送消息。'}</pre>
      </div>
    </form>
  )

  const renderRunsTab = () => (
    <div className="ss-runs-wrap">
      <div className="ss-runs-head">
        <div className="ss-seg" role="tablist" aria-label="日志筛选">
          {RUN_FILTERS.map((f) => (
            <button
              key={f.id}
              type="button"
              role="tab"
              aria-selected={runFilter === f.id}
              className={runFilter === f.id ? 'active' : ''}
              onClick={() => setRunFilter(f.id)}
            >
              {f.label}
            </button>
          ))}
        </div>
        <button className="btn sm" type="button" disabled={locked} onClick={() => void loadSkills()}>
          <RefreshCw size={13} className={loading ? 'ss-spin' : ''} aria-hidden="true" /> 刷新
        </button>
      </div>
      {visibleRuns.length === 0 ? (
        <div className="ss-empty small">
          <ScrollText size={22} aria-hidden="true" />
          <p>暂无运行日志</p>
        </div>
      ) : (
        <ul className="ss-runs">
          {visibleRuns.map((r, i) => {
            const failed = isFailed(r.status)
            const summary = r.error || r.summary || truncate(JSON.stringify(maskSecrets(r.output ?? {})), 160)
            return (
              <li
                key={`${r.run_id ?? r.id ?? i}-${r.created_at ?? ''}`}
                className={`ss-run${failed ? ' failed' : ''}`}
              >
                <details>
                  <summary>
                    <span className="ss-run-top">
                      {failed ? (
                        <CircleX size={14} aria-hidden="true" />
                      ) : (
                        <CircleCheck size={14} aria-hidden="true" />
                      )}
                      <strong>{nameById.get(r.skill_id) ?? r.skill_id}</strong>
                      <span className={`ss-tag ${failed ? 'risk' : 'ok'}`}>{statusLabel(r.status)}</span>
                      <time>{fmtTime(r.created_at)}</time>
                    </span>
                    <span className="ss-run-sum">{summary}</span>
                  </summary>
                  <pre>{JSON.stringify(maskSecrets(r), null, 2)}</pre>
                </details>
              </li>
            )
          })}
        </ul>
      )}
    </div>
  )

  const renderImportTab = () => (
    <form className="ss-import" onSubmit={(e: FormEvent<HTMLFormElement>) => void submitImport(e)}>
      <div className="ss-note">
        <ShieldAlert size={15} aria-hidden="true" />
        <span>仅导入可信来源的技能。包含“脚本执行”权限的技能可在本机运行代码，安装前会再次确认。</span>
      </div>
      <div className="ss-grid">
        <Field label="来源类型">
          <select
            value={importType}
            onChange={(e: ChangeEvent<HTMLSelectElement>) => setImportType(e.target.value)}
          >
            {IMPORT_TYPES.map((t) => (
              <option key={t.value} value={t.value}>
                {t.label}
              </option>
            ))}
          </select>
        </Field>
        <Field label="技能名称（可选）">
          <input
            value={importName}
            placeholder="留空使用清单中的名称"
            onChange={(e: ChangeEvent<HTMLInputElement>) => setImportName(e.target.value)}
          />
        </Field>
        <Field label="内容" wide hint="粘贴 OpenAPI JSON / YAML、SKILL.md 或 ZIP Base64，也可直接选择文件">
          <textarea
            className="ss-code"
            rows={8}
            spellCheck={false}
            value={importContent}
            onChange={(e: ChangeEvent<HTMLTextAreaElement>) => setImportContent(e.target.value)}
          />
        </Field>
      </div>
      <div className="ss-inline-actions">
        <label className="btn ss-file-btn">
          <FileUp size={15} aria-hidden="true" /> 选择文件
          <input
            type="file"
            accept=".json,.md,.zip,.txt,.yaml,.yml"
            onChange={(e: ChangeEvent<HTMLInputElement>) => void onImportFile(e)}
          />
        </label>
        {importContent ? (
          <button className="btn ghost" type="button" onClick={() => setImportContent('')}>
            <X size={15} aria-hidden="true" /> 清空
          </button>
        ) : null}
        <button className="btn primary" type="submit" disabled={locked || !importContent.trim()}>
          {spin('import', <PackagePlus size={15} aria-hidden="true" />)}
          {busy === 'import' ? '导入中' : '安装导入'}
        </button>
      </div>
    </form>
  )

  return (
    <section className="panel panel-SkillStudio">
      <header className="ss-toolbar">
        <div className="ss-stats">
          <span className="ss-stat">
            <Puzzle size={13} aria-hidden="true" />
            技能 <b>{stats.total}</b>
          </span>
          <span className="ss-stat ok">
            <Zap size={13} aria-hidden="true" />
            启用 <b>{stats.enabled}</b> · 已验证 <b>{skills.filter(s => s.readiness?.state === 'verified').length}</b>
          </span>
          <span className="ss-stat">
            <Boxes size={13} aria-hidden="true" />
            自定义 <b>{stats.custom}</b>
          </span>
          <span className={`ss-stat${stats.failed ? ' bad' : ''}`}>
            <TriangleAlert size={13} aria-hidden="true" />
            失败 <b>{stats.failed}</b>
          </span>
        </div>
        <div className="ss-toolbar-actions">
          <button
            className="btn sm"
            type="button"
            disabled={locked}
            onClick={() => void loadSkills()}
            aria-label="刷新技能"
          >
            <RefreshCw size={14} className={loading ? 'ss-spin' : ''} aria-hidden="true" />
            <span className="ss-hide-xs">刷新</span>
          </button>
          <button className="btn sm primary" type="button" onClick={() => setTab('import')}>
            <PackagePlus size={14} aria-hidden="true" />
            导入
          </button>
        </div>
      </header>

      <div className="ss-layout">
        <aside className="ss-sidebar" aria-label="技能列表">
          <label className="ss-search">
            <Search size={14} aria-hidden="true" />
            <input
              type="search"
              value={query}
              placeholder="搜索名称、ID、触发词"
              onChange={(e: ChangeEvent<HTMLInputElement>) => setQuery(e.target.value)}
            />
          </label>
          <div className="ss-seg" role="tablist" aria-label="技能筛选">
            {LIST_FILTERS.map((f) => (
              <button
                key={f.id}
                type="button"
                role="tab"
                aria-selected={listFilter === f.id}
                className={listFilter === f.id ? 'active' : ''}
                onClick={() => setListFilter(f.id)}
              >
                {f.label}
              </button>
            ))}
          </div>
          <ul className="ss-list">
            {!loaded ? <li className="ss-muted ss-list-empty">加载中…</li> : null}
            {loaded && filteredSkills.length === 0 ? (
              <li className="ss-muted ss-list-empty">没有匹配的技能</li>
            ) : null}
            {filteredSkills.map((s) => {
              const active = s.skill_id === selectedId
              return (
                <li
                  key={s.skill_id}
                  className={`ss-item${active ? ' active' : ''}${s.enabled ? '' : ' off'}`}
                >
                  <button
                    type="button"
                    className="ss-item-main"
                    disabled={locked}
                    aria-current={active ? 'true' : undefined}
                    onClick={() => selectSkill(s.skill_id)}
                  >
                    <span className="ss-item-icon">
                      <SkillGlyph id={s.skill_id} size={16} />
                    </span>
                    <span className="ss-item-text">
                      <strong>{skillName(s)}</strong>
                      <small>{s.readiness ? healthLabel(s.readiness) : s.skill_id}</small>
                    </span>
                    {s.source !== 'builtin' ? <span className="ss-tag custom">自定义</span> : null}
                  </button>
                  <button
                    type="button"
                    className={`ss-power${s.enabled ? ' on' : ''}`}
                    aria-pressed={Boolean(s.enabled)}
                    aria-label={`${s.enabled ? '禁用' : '启用'} ${skillName(s)}`}
                    title={s.enabled ? '点击禁用' : '点击启用'}
                    disabled={locked}
                    onClick={() => void toggleSkill(s)}
                  >
                    {busy === `toggle:${s.skill_id}` ? (
                      <LoaderCircle size={14} className="ss-spin" aria-hidden="true" />
                    ) : (
                      <Power size={14} aria-hidden="true" />
                    )}
                  </button>
                </li>
              )
            })}
          </ul>
        </aside>

        <div className="ss-main" ref={mainRef}>
          {skill && tab !== 'import' ? (
            <div className="ss-head">
              <span className="ss-head-icon">
                <SkillGlyph id={skill.skill_id} size={18} />
              </span>
              <div className="ss-head-text">
                <h2>{skillName(skill)}</h2>
                <small>
                  {skill.skill_id}
                  {skill.version ? ` · v${skill.version}` : ''} ·{' '}
                  {skill.source === 'builtin' ? '内置' : '自定义'}
                </small>
              </div>
              <span className={`ss-pill${skill.enabled ? ' ok' : ''}`}>
                {skill.enabled ? '已启用' : '已禁用'}
              </span>
            </div>
          ) : null}

          <nav className="ss-tabs" role="tablist" aria-label="技能面板">
            {TABS.map((t) => {
              const Icon = t.icon
              return (
                <button
                  key={t.id}
                  type="button"
                  role="tab"
                  aria-selected={tab === t.id}
                  className={tab === t.id ? 'active' : ''}
                  onClick={() => setTab(t.id)}
                >
                  <Icon size={14} aria-hidden="true" />
                  {t.label}
                  {t.id === 'config' && dirty ? <span className="ss-dot" aria-label="未保存" /> : null}
                  {t.id === 'runs' && runs.length ? <span className="ss-count">{runs.length}</span> : null}
                </button>
              )
            })}
          </nav>

          <div className="ss-body">
            {skill && <SkillHealth value={skill.readiness} />}
            {tab === 'config' ? renderConfigTab() : null}
            {tab === 'test' ? renderTestTab() : null}
            {tab === 'runs' ? renderRunsTab() : null}
            {tab === 'import' ? renderImportTab() : null}
          </div>
        </div>
      </div>
    </section>
  )
}
