import { useState, useEffect, useCallback, useRef } from 'react'
import { createRoot } from 'react-dom/client'
import {
  LayoutDashboard,
  MessagesSquare,
  History,
  Sparkles,
  Boxes,
  Workflow,
  Activity,
  ScrollText,
  Settings2,
  UserRound,
  SlidersHorizontal,
  Brain,
  Images,
  Database,
  BookOpen,
  Bell,
  Puzzle,
  ArrowUpRight,
  ChevronRight,
  Search,
  RefreshCw,
  PanelLeft,
  Users,
  ArrowRight,
  Send,
  FileText,
  Check,
  CheckCheck,
  X,
  AlertCircle,
  Radio,
  Monitor,
  BrainCircuit,
} from 'lucide-react'
import { api, pageData, desktopLink, type Live, type Session, type Notify, timeLabel } from './api'
import Landscape from './Landscape'
import { Models } from './Models'
import { Settings } from './Settings'
import { History as Registry } from './History'
import { HistorySync } from './HistorySync'
import { Automation } from './Automation'
import { Tools } from './Tools'
import { Groups } from './Groups'
import { Inbox } from './Inbox'
import { Talk } from './Talk'
import { Persona } from './Persona'
import { Diagnostics } from './Diagnostics'
import { Traces } from './Traces'
import { Notifications } from './Notifications'
import { ReplyLab } from './ReplyLab'
import { DataVault } from './DataVault'
import { MemoryHub } from './MemoryHub'
import { SkillStudio } from './SkillStudio'
import './app.css'
import './inbox.css'
import './shell.css'

const items = [
  { id: 'home', name: '工作概览', icon: LayoutDashboard, area: '工作空间' },
  { id: 'inbox', name: '消息中心', icon: MessagesSquare, area: '工作空间' },
  { id: 'groups', name: '群组与成员', icon: Users, area: '工作空间' },
  { id: 'history', name: '消息归档', icon: History, area: '工作空间' },
  { id: 'history-sync', name: '历史同步', icon: RefreshCw, area: '工作空间' },
  { id: 'automation', name: '自动接话', icon: Workflow, area: '智能助手' },
  { id: 'talk', name: '全局接话策略', icon: SlidersHorizontal, area: '智能助手' },
  { id: 'persona', name: '人格设置', icon: UserRound, area: '智能助手' },
  { id: 'test', name: '回复调试', icon: BookOpen, area: '智能助手' },
  { id: 'models', name: '模型管理', icon: BrainCircuit, area: '智能助手' },
  { id: 'memory', name: '群记忆', icon: Brain, area: '数据与扩展' },
  { id: 'database', name: '记忆数据库', icon: Database, area: '数据与扩展' },
  { id: 'photos', name: '照片库', icon: Images, area: '数据与扩展' },
  { id: 'tools', name: '扩展中心', icon: Boxes, area: '数据与扩展' },
  { id: 'skills', name: '技能管理', icon: Puzzle, area: '数据与扩展' },
  { id: 'diagnostics', name: '功能诊断', icon: Activity, area: '系统管理' },
  { id: 'notifications', name: '通知设置', icon: Bell, area: '系统管理' },
  { id: 'services', name: '服务状态', icon: Activity, area: '系统管理' },
  { id: 'logs', name: '运行日志', icon: ScrollText, area: '系统管理' },
  { id: 'traces', name: '消息处理追踪', icon: Workflow, area: '系统管理' },
  { id: 'settings', name: '系统设置', icon: Settings2, area: '系统管理' },
]
const primary = [
  { label: '日常', ids: ['home', 'inbox', 'groups', 'automation'] },
  { label: '管理', ids: ['memory', 'tools', 'settings'] },
]
const groups = [
  ['inbox', 'history', 'history-sync'],
  ['automation', 'talk', 'persona', 'models', 'test'],
  ['memory', 'database', 'photos'],
  ['tools', 'skills'],
  ['settings', 'diagnostics', 'notifications', 'services', 'logs', 'traces'],
]
const parents = Object.fromEntries(groups.flatMap(([first, ...others]) => others.map((id) => [id, first])))
const keywords: Record<string, string> = {
  groups: '群聊 名单 群员 通讯录 成员 昵称',
  'history-sync': '聊天记录 数据源 历史库 同步进度 补收 漏收 去重 导入 快照 待核对',
  automation: '回复 频率 规则 策略 接话设置',
  test: '试聊 调试',
  models: '大模型 API DeepSeek 密钥',
  settings: '夜间 自动登录 守护 重启',
  tools: '工具 搜索 联网 技能',
  diagnostics: '诊断 原图 图片 视觉 召回 长期记忆 队列 异步 掉线 补收 接话习惯 兴趣画像 跟话题 动态接话意愿 接话判断 候选句 引用 重试 隔离 去重 断线 重连',
  services: '诊断 健康 同步',
  traces: '追踪 跟踪 消息处理 流程 阶段 原图 耗时 错误 排查 多群 群窗口 监听',
}
const quickItems = [
  ...items,
  { id: 'automation?view=settings', name: '群设置 · 接话规则与频率', icon: SlidersHorizontal },
  { id: 'automation?view=simulate', name: '接话模拟', icon: Sparkles },
  { id: 'automation?view=records', name: '记录与草稿', icon: History },
]
// Begin only the selected menu's lightweight reads on pointer or keyboard intent.
// Guard probes, Clawbot, the live desktop and scoped records stay on demand.
const resources: Partial<Record<string, Parameters<typeof pageData>[0][]>> = {
  settings: ['/api/status-lite', '/api/desktop-settings'],
  notifications: ['/api/status-lite'],
  memory: ['/api/chats', '/api/status-lite'],
  database: ['/api/chats'],
  photos: ['/api/chats', '/api/status-lite'],
  tools: ['/api/skills'],
  skills: ['/api/skills'],
  talk: ['/api/status-lite'],
  models: ['/v1/models'],
}
const menuIntent = (id: string) => {
  const warm = () => resources[id]?.forEach((url) => void pageData(url).catch(() => {}))
  return {
    onPointerDown: (e: React.PointerEvent) => {
      if (e.button === 0 && !e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) warm()
    },
    onKeyDown: (e: React.KeyboardEvent) => {
      if (e.key === 'Enter') warm()
    },
  }
}
const route = () => items.find((i) => i.id === location.hash.slice(1).split('?')[0]) ?? items[0]
const nav = (id: string) => {
  location.hash = id
}
export function Avatar({ name, size = 40 }: { name: string; size?: number }) {
  const i = Array.from(name).reduce((a, b) => a + (b.codePointAt(0) || 0), 0) % 6
  const c = [
    ['#d9ebf7', '#336587'],
    ['#fae8d9', '#a25e2f'],
    ['#e5e2f7', '#6758a3'],
    ['#e9efca', '#657a2f'],
    ['#f8dfe2', '#a24e63'],
    ['#d8efe9', '#26715e'],
  ][i]
  return (
    <span
      className="avatar"
      style={{ background: c[0], color: c[1], width: size, height: size, fontSize: Math.round(size * 0.39) }}
    >
      {name === '文件传输助手' ? <FileText size={size * 0.47} /> : Array.from(name)[0] || <Users size={18} />}
    </span>
  )
}
export function SessionRow({
  row,
  onClick,
  active = false,
  hide = false,
}: {
  row: Session
  onClick: () => void
  active?: boolean
  hide?: boolean
}) {
  return (
    <button
      className={'session-row' + (active ? ' selected' : '')}
      disabled={row.duplicate}
      title={row.duplicate ? '同名会话，无法唯一定位' : row.name}
      onClick={onClick}
    >
      <Avatar name={row.name} />
      <div className="rowinfo">
        <span>
          <b>{row.name}</b>
          {row.selected && <i className="session-dot" />}
          <small>{row.time || ''}</small>
        </span>
        <span>
          <span className="preview">
            {row.duplicate ? '同名会话，请在微信核对' : hide ? '••••••••' : row.preview || '暂无预览'}
          </span>
          {!!row.unread && <em>{row.unread}</em>}
        </span>
      </div>
    </button>
  )
}
type HomeProps = { live: Live | null; data: any; onOpen: (s: Session) => void; err: string }
function desktopState(live: Live | null, err: string) {
  if (err) return '连接异常'
  return live?.signed_out === false ? '暂未见会话' : '等待登录'
}
function Home({ live, data, onOpen, err }: HomeProps) {
  const d = data?.deliveries,
    rule = data?.rule,
    profile = data?.models?.profiles?.find((p: any) => p.active),
    h = live?.verified,
    outsideChat = live?.signed_out === false && !live.logged_in
  const [hide, privacy] = useState(localStorage.getItem('private') !== 'off')
  const statuses = [
    ['微信桌面', live?.logged_in ? '已登录' : desktopState(live, err), live?.logged_in, 'services', Monitor],
    ['AI 模型', profile?.configured ? profile.model : '未配置', profile?.configured, 'models', Sparkles],
    [
      '自动接话',
      data?.active_rules > 1
        ? data.active_rules + ' 个群已启用'
        : ({ draft: '仅草稿', off: '已关闭', auto: '自动发送' } as any)[rule?.mode] || '待读取',
      rule?.mode === 'auto',
      'automation',
      Workflow,
    ],
    [
      '历史同步',
      !data?.history_sync
        ? '暂无数据'
        : data.history_sync.review
          ? data.history_sync.review + ' 条待核对'
          : data.history_sync.enabled
            ? data.history_sync.enabled + ' 群开启 · 补收 ' + data.history_sync.recovered
            : '未开启',
      !!data?.history_sync?.last_at && !!data.history_sync.enabled && !data.history_sync.review,
      'history-sync',
      History,
    ],
  ] as const
  const recent = d?.items?.slice(0, 3) || []
  const [guide, setGuide] = useState<boolean | null>(null)
  const showGuide = guide ?? (data != null && !data?.active_rules)
  const currentGroup = h && live?.group ? live.active : ''
  const target = currentGroup ? '?chat=' + encodeURIComponent(currentGroup) : ''
  const groupParam =
    currentGroup && currentGroup === rule?.chat ? '&chat=' + encodeURIComponent(currentGroup) : ''
  const steps = [
    {
      name: '登录微信',
      hint: live?.logged_in ? '已登录' : outsideChat ? '在微信打开会话列表' : '在微信桌面扫码',
      done: live?.logged_in,
      href: desktopLink,
    },
    { name: '选择群聊', hint: currentGroup || '在消息中心打开群聊', done: !!currentGroup, href: '#inbox' },
    {
      name: '连接模型',
      hint: profile?.configured ? profile.model : '填写并测试 API',
      done: profile?.configured,
      href: '#models',
    },
    { name: '设置接话', hint: '核对群名，先试草稿', href: '#automation?view=settings' + groupParam },
    { name: '模拟验证', hint: '不会发到群里', href: '#automation?view=simulate' + groupParam },
  ]

  return (
    <div className="home">
      <section className="hero">
        <Landscape />
        <div className="hero-text">
          <div className="hero-label">
            <span className={h ? 'dot' : 'dot quiet'} />
            {h ? '当前微信会话' : live?.logged_in ? '已连接微信' : '微信桌面'}
          </div>
          <h2>
            {live?.active || (live?.logged_in ? '请选择会话' : outsideChat ? '暂未显示会话' : '等待微信连接')}
            {h && live?.group && (
              <span>
                <Users size={14} />
                {live.members} 人
              </span>
            )}
          </h2>
          <p>
            {h
              ? '当前窗口可见 ' + live?.messages.length + ' 条消息'
              : outsideChat
                ? '前往群组目录，查看已发现的群和监听状态'
                : '登录后可在消息中心查看微信会话'}
          </p>
          <div className="start-actions">
            <a className="btn primary" href="#inbox">
              进入消息中心 <ArrowRight size={15} />
            </a>
            <a className="btn" href={'#groups' + target}>
              {currentGroup ? '群成员' : '群组目录'} <Users size={15} />
            </a>
            <button
              className="link"
              aria-controls="guide"
              aria-expanded={showGuide}
              onClick={() => setGuide(!showGuide)}
            >
              <BookOpen size={15} /> 快速上手
            </button>
          </div>
        </div>
      </section>
      <section id="guide" className="panel guide" hidden={!showGuide} aria-label="快速上手">
        <div className="guide-steps">
          {steps.map(({ name, href, hint, done }, i) => (
            <a href={href} key={name} target={i === 0 ? '_blank' : undefined} rel="noopener">
              <span className={done ? 'ready' : ''}>{done ? <Check size={15} /> : i + 1}</span>
              <div>
                <b>{name}</b>
                <small>{hint}</small>
              </div>
              <ChevronRight size={14} />
            </a>
          ))}
        </div>
        <p>
          在「群组与成员」查看自动发现的群。确认模拟结果后，在「自动接话」为目标群开启自动发送并保存。切换聊天后仍会按各群规则接话。
        </p>
      </section>
      <div className="metrics">
        {[
          [MessagesSquare, '桌面会话', live?.sessions.length, 'inbox', 'jade'],
          [Radio, '监听收录', d?.received, 'history', 'blue'],
          [FileText, '接话草稿', d?.drafts, 'automation?view=records', 'purple'],
          [Send, '已发送', d?.sent, 'automation?view=records', 'amber'],
        ].map(([I, title, n, id, tone]: any, i) => (
          <button className="metric panel" key={id + i} onClick={() => nav(id)}>
            <span className={'tile ' + tone}>
              <I size={20} />
            </span>
            <span className="metric-data">
              <span>{title}</span>
              <b>{n ?? '—'}</b>
            </span>
            <small>{i === 0 ? '当前' : '今日'}</small>
          </button>
        ))}
      </div>
      <div className="columns">
        <section className="panel recent">
          <div className="card-heading">
            <h3>最近会话</h3>
            <div className="inline">
              <button
                className="link subtle"
                onClick={() => {
                  localStorage.setItem('private', hide ? 'off' : 'on')
                  privacy(!hide)
                }}
              >
                {hide ? '显示预览' : '隐藏预览'}
              </button>
              <i className="divider" />
              <button className="link" onClick={() => nav('inbox')}>
                查看全部 <ChevronRight size={15} />
              </button>
            </div>
          </div>
          {live?.sessions?.slice(0, 5).map((s, i) => (
            <SessionRow key={s.name + i} row={s} hide={hide} onClick={() => onOpen(s)} />
          ))}
          {!live?.sessions.length && (
            <div className="empty">
              <MessagesSquare />
              {err || '微信桌面没有可见会话'}
            </div>
          )}
        </section>
        <div className="stack">
          <section className="panel status-panel">
            <div className="card-heading">
              <h3>运行状态</h3>
              <button className="link" onClick={() => nav('services')}>
                诊断 <ArrowUpRight size={15} />
              </button>
            </div>
            {statuses.map(([name, status, ok, id, I]) => (
              <button key={name} className="status-row" onClick={() => nav(id)}>
                <I size={17} />
                <span>{name}</span>
                <b className={ok ? 'ok-text' : ''}>
                  <i className={ok ? 'dot' : 'dot quiet'} />
                  {status}
                </b>
                <ChevronRight size={14} />
              </button>
            ))}
          </section>
          <section className="panel dispatch">
            <div className="card-heading">
              <h3>最近投递</h3>
              <button className="link" onClick={() => nav('logs')}>
                日志 <ArrowUpRight size={15} />
              </button>
            </div>
            {recent.map((r: any) => (
              <div className="delivery" key={r.id}>
                <CheckCheck size={16} />
                <b>{r.chat}</b>
                <span>
                  {r.state === 'confirmed'
                    ? '已回显'
                    : r.state === 'pending'
                      ? '处理中'
                      : r.state === 'failed'
                        ? '已拦截'
                        : '待核对'}
                </span>
                <small>{timeLabel(r.time).slice(-5)}</small>
              </div>
            ))}
            {!recent.length && <p className="no-activity">暂无工作台投递记录</p>}
          </section>
        </div>
      </div>
    </div>
  )
}
function App() {
  const [page, setPage] = useState(route),
    [compact, setCompact] = useState(false),
    [drawer, setDrawer] = useState(false),
    [modal, setModal] = useState(false),
    [q, setQ] = useState('')
  const [live, setLive] = useState<Live | null>(null),
    [data, setData] = useState<any>(null),
    [err, setErr] = useState(''),
    [busy, setBusy] = useState(false),
    [updated, setUpdated] = useState('')
  const [notice, setNotice] = useState<{ text: string; bad?: boolean } | null>(null)
  const timer = useRef(0),
    seq = useRef(0),
    pendingRead = useRef(0),
    changing = useRef(false)
  const notify: Notify = useCallback((text, bad) => {
    setNotice({ text, bad })
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(() => setNotice(null), bad ? 8000 : 3400)
  }, [])
  const read = useCallback(
    async (full = true, automatic = false) => {
      if (changing.current || document.hidden || (automatic && pendingRead.current)) return
      const token = ++seq.current
      pendingRead.current = token
      // A slow archive or desktop must not delay the independent panel.
      const desktop = api<Live>('/v1/live')
        .then((value) => {
          if (token !== seq.current) return
          setLive(value)
          setErr('')
          setUpdated(new Date().toLocaleTimeString('zh-CN', { hour12: false }))
        })
        .catch((e) => {
          if (token !== seq.current) return
          setLive(null)
          setErr(e.message)
        })
      const overview =
        full &&
        api('/v1/overview')
          .then((value) => {
            if (token === seq.current) setData(value)
          })
          .catch((e) => {
            if (token === seq.current) notify(e.message, true)
          })
      await Promise.all([desktop, overview])
      if (pendingRead.current === token) pendingRead.current = 0
    },
    [notify],
  )
  const refresh = useCallback(async () => {
    if (changing.current) return
    setBusy(true)
    await read()
    setBusy(false)
  }, [read])
  const open = useCallback(
    async (s: Session | string) => {
      const name = typeof s === 'string' ? s : s.name
      if (changing.current || !name) return
      ++seq.current
      changing.current = true
      setBusy(true)
      try {
        const l = await api<Live>('/v1/open', { chat: name })
        setLive(l)
        setErr('')
        nav('inbox')
        setModal(false)
      } catch (e: any) {
        notify(e.message, true)
      } finally {
        changing.current = false
        setBusy(false)
        void read()
      }
    },
    [notify, read],
  )
  useEffect(() => {
    const change = () => {
      setPage(route())
      setDrawer(false)
      setModal(false)
      window.scrollTo(0, 0)
    }
    const key = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault()
        setQ('')
        setModal(true)
      }
      if (e.key === 'Escape') {
        setDrawer(false)
        setModal(false)
      }
    }
    window.addEventListener('hashchange', change)
    window.addEventListener('keydown', key)
    return () => {
      window.removeEventListener('hashchange', change)
      window.removeEventListener('keydown', key)
    }
  }, [])
  const pollView = ['home', 'inbox', 'automation'].includes(page.id) ? page.id : 'admin'
  useEffect(() => {
    let n = 0
    void read()
    const id = window.setInterval(
      () => {
        if (!document.hidden) void read(pollView !== 'inbox' || ++n % 5 === 0, true)
      },
      pollView === 'inbox' ? 3000 : 15000,
    )
    const check = () => {
      if (!document.hidden) void read()
    }
    document.addEventListener('visibilitychange', check)
    return () => {
      window.clearInterval(id)
      document.removeEventListener('visibilitychange', check)
    }
  }, [pollView, read])
  const id = page.id
  const date = new Intl.DateTimeFormat('zh-CN', {
    month: 'long',
    day: 'numeric',
    weekday: 'long',
    timeZone: 'Asia/Shanghai',
  }).format(new Date())
  return (
    <div className={'shell' + (compact ? ' compact' : '') + (drawer ? ' drawer' : '')}>
      {drawer && <button className="scrim" aria-label="关闭侧边栏" onClick={() => setDrawer(false)} />}
      <aside className="sidebar">
        <a className="brand" href="#home">
          <img src="/mark.svg" alt="" width="38" />
          <div>
            微信工作台<small>WeChat Agent</small>
          </div>
        </a>
        <nav aria-label="主导航">
          {primary.map(({ label: group, ids }) => (
            <div key={group} className="navgroup">
              <div className="nav-label">{group}</div>
              {ids
                .map((id) => items.find((item) => item.id === id)!)
                .map((i) => (
                  <a
                    key={i.id}
                    {...menuIntent(i.id)}
                    className={'navlink' + ((parents[id] || id) === i.id ? ' active' : '')}
                    aria-current={id === i.id ? 'page' : parents[id] === i.id ? 'location' : undefined}
                    href={'#' + i.id}
                    onClick={() => setDrawer(false)}
                    title={i.name}
                    aria-label={i.name}
                  >
                    <i.icon size={18} />
                    <span>{i.name}</span>
                    {i.id === 'inbox' && !!live?.sessions?.length && <b>{live.sessions.length}</b>}
                  </a>
                ))}
            </div>
          ))}
        </nav>
        <div className="sidebar-foot">
          <div className="instance">
            <span className="instance-icon">
              <Monitor size={18} />
            </span>
            <div>
              <strong>本地服务</strong>
              <small>Rust{data?.version ? ' · v' + data.version : ''}</small>
            </div>
            <i className={live ? 'dot' : 'dot quiet'} />
          </div>
        </div>
      </aside>
      <div className="body-col">
        <header className="top">
          <div className="inline">
            <button
              className="iconbtn"
              aria-label="切换菜单"
              onClick={() =>
                window.matchMedia('(max-width: 900px)').matches ? setDrawer(!drawer) : setCompact(!compact)
              }
            >
              <PanelLeft size={19} />
            </button>
            <span className="separator" />
            <span className="crumb">{page.area}</span>
            <ChevronRight className="crumb" size={14} />
            <strong>{page.name}</strong>
          </div>
          <div className="inline bar-end">
            <button
              className="quick"
              aria-label="搜索会话和功能"
              onClick={() => {
                setQ('')
                setModal(true)
              }}
            >
              <Search size={16} />
              <span>搜索会话或功能</span>
              <kbd>Ctrl K</kbd>
            </button>
            <span className="separator" />
            <span className={'connection' + (live?.logged_in ? '' : ' offline')}>
              <i className="dot" />
              {live?.logged_in ? '微信在线' : desktopState(live, err)}
            </span>
            <button
              className="iconbtn"
              aria-label="刷新"
              title={'刷新 · ' + updated}
              onClick={refresh}
              disabled={busy}
            >
              <RefreshCw size={17} className={busy ? 'spin' : ''} />
            </button>
          </div>
        </header>
        <main className={'main page-' + id}>
          {id !== 'inbox' && (
            <div className="titlebar">
              <div>
                <h1>{page.name}</h1>
                {id === 'home' && <span>{date}</span>}
              </div>
              {groups
                .filter((g) => g.includes(id))
                .map((g) => (
                  <nav aria-label="相关功能" className="workspace-tabs" key={g[0]}>
                    {g.map((r) => (
                      <a
                        key={r}
                        {...menuIntent(r)}
                        href={'#' + r}
                        aria-current={id === r ? 'page' : undefined}
                      >
                        {items.find((i) => i.id === r)?.name}
                      </a>
                    ))}
                  </nav>
                ))}
              <a className="btn desktop-entry" target="_blank" rel="noopener" href={desktopLink}>
                <Monitor size={16} />
                微信桌面
                <ArrowUpRight size={14} />
              </a>
            </div>
          )}
          {err && (
            <div className="errorbar">
              <AlertCircle size={16} />
              {err}
              <button onClick={refresh}>重试</button>
            </div>
          )}
          {live?.signed_out && (
            <div className="errorbar" role="alert">
              <AlertCircle size={16} />
              微信当前未登录，收发已中断。请在微信桌面检查扫码或手机确认提示。
              <a href={desktopLink} target="_blank" rel="noopener">
                打开桌面 ↗
              </a>
              <a href="#diagnostics?tab=recovery">在线与补收</a>
            </div>
          )}
          {id === 'home' && <Home data={data} live={live} onOpen={open} err={err} />}
          {id === 'inbox' && (
            <Inbox live={live} overview={data} open={open} busy={busy} refresh={refresh} notify={notify} />
          )}
          {id === 'groups' && <Groups />}
          {id === 'models' && <Models onChange={refresh} />}
          {(id === 'settings' || id === 'services') && <Settings key={id} page={id} />}
          {(id === 'history' || id === 'logs') && <Registry key={id} page={id} />}
          {id === 'history-sync' && <HistorySync notify={notify} />}
          {id === 'automation' && (
            <Automation live={live} overview={data} onChange={refresh} notify={notify} />
          )}
          {id === 'tools' && <Tools />}
          {id === 'talk' && <Talk notify={notify} />}
          {id === 'persona' && <Persona notify={notify} />}
          {id === 'traces' && <Traces />}
          {id === 'diagnostics' && <Diagnostics key={location.hash} notify={notify} />}
          {id === 'notifications' && <Notifications notify={notify} />}
          {id === 'test' && <ReplyLab notify={notify} />}
          {id === 'memory' && <MemoryHub notify={notify} />}
          {(id === 'photos' || id === 'database') && <DataVault key={id} page={id} notify={notify} />}
          {id === 'skills' && <SkillStudio notify={notify} />}
        </main>
      </div>
      {modal && (
        <div
          className="overlay"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setModal(false)
          }}
        >
          <section className="palette panel" role="dialog" aria-label="快速访问">
            <div className="inline">
              <Search size={19} />
              <input
                autoFocus
                placeholder="输入会话名或功能名称"
                value={q}
                onChange={(e) => setQ(e.target.value)}
              />
              <button className="iconbtn" onClick={() => setModal(false)}>
                <X size={18} />
              </button>
            </div>
            {live?.sessions
              .filter((s) => s.name.includes(q.trim()))
              .map((s, i) => (
                <SessionRow key={i} row={s} hide onClick={() => open(s)} />
              ))}
            {quickItems
              .filter((i) =>
                (i.name + ' ' + (keywords[i.id] || '')).toLowerCase().includes(q.trim().toLowerCase()),
              )
              .map((i) => (
                <a className="palette-nav" href={'#' + i.id} key={i.id} onClick={() => setModal(false)}>
                  <i.icon size={17} />
                  {i.name}
                  <ChevronRight size={14} />
                </a>
              ))}
            {q.trim() && (
              <button className="palette-nav" onClick={() => open(q.trim())}>
                <Search size={16} />
                在微信中查找群聊「{q.trim()}」
              </button>
            )}
          </section>
        </div>
      )}
      {notice && (
        <button
          className={'toast' + (notice.bad ? ' bad' : '')}
          role="status"
          onClick={() => setNotice(null)}
        >
          {notice.bad ? <AlertCircle /> : <Check />}
          {notice.text}
          <X size={15} />
        </button>
      )}
    </div>
  )
}
createRoot(document.getElementById('root')!).render(<App />)
