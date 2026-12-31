import { useEffect, useRef, useState } from 'react'
import {
  Activity,
  Archive,
  ArrowDownLeft,
  ArrowUpRight,
  Check,
  ChevronLeft,
  ChevronRight,
  CircleAlert,
  Copy,
  Download,
  FileText,
  Inbox,
  Lightbulb,
  ListFilter,
  RefreshCw,
  Search,
  Send,
  Users,
  X,
} from 'lucide-react'
import { api, restoreDraft } from './api'
import './history.css'

type Section = 'history' | 'logs'
const sections = {
  history: ['records', 'messages', 'facts', 'chats'],
  logs: ['deliveries', 'system'],
} as const
type Tab = (typeof sections)[Section][number]
type Scope = { id: string; name: string }
type Entry = {
  time: string
  id?: string | number
  chat?: string
  chat_id?: string
  sender?: string
  text?: string
  kind?: string
  level?: string
  source?: string
  state?: string
  group?: boolean
  message_count?: number
  status?: string
  category?: string
  mode?: string
}
type Result = { items: Entry[]; available?: boolean; has_more?: boolean; tail_limited?: boolean }
const tabs = {
  records: {
    label: '工作台记录',
    icon: Inbox,
    search: '搜索消息和草稿',
    empty: '收发的消息和保存的草稿会显示在这里。',
  },
  messages: {
    label: '历史消息',
    icon: Archive,
    search: '搜索历史消息',
    empty: '此处检索微信历史库。桌面和文件导入的记录可在分群补收中核对。',
  },
  facts: {
    label: '记忆事实',
    icon: Lightbulb,
    search: '搜索人物、内容或类别',
    empty: '提取并保存的记忆会显示在这里。',
  },
  chats: { label: '会话', icon: Users, search: '搜索会话名称或 ID', empty: '这里会列出已归档的群聊和私聊。' },
  deliveries: {
    label: '投递记录',
    icon: Send,
    search: '搜索会话或投递编号',
    empty: '通过工作台发送消息后，可在这里核对结果。',
  },
  system: {
    label: '系统日志',
    icon: Activity,
    search: '搜索日志或模块',
    empty: '接入模型、运行技能或登录守护产生的事件会显示在这里。',
  },
}
const types: Partial<Record<Tab, Record<string, string>>> = {
  records: { received: '收到', sent: '已发送', draft: '草稿', snapshot: '会话快照', error: '异常' },
  deliveries: { confirmed: '已确认', pending: '待确认', uncertain: '需核对', failed: '失败' },
  system: { info: '信息', success: '成功', warning: '警告', error: '错误', debug: '调试' },
}
const modules: Record<string, string> = {
  auto_reply: '自动回复',
  llm: '模型',
  skill: '技能',
  wechat_send: '微信发送',
  login_guard: '登录守护',
  memory: '记忆',
  system: '系统',
  api: '接口',
}
const PAGE = 16
const date = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai',
  year: 'numeric',
  month: '2-digit',
  day: '2-digit',
  hourCycle: 'h23',
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
})

function stamp(time: string) {
  const at = new Date(time)
  return Number.isFinite(at.getTime()) ? date.format(at) : '—'
}

function badge(tab: Tab, row: Entry) {
  if (tab === 'messages') return row.sender || '未标注'
  if (tab === 'chats') return row.group ? '群聊' : '私聊'
  if (tab === 'facts') return row.status === 'disabled' ? '已停用' : row.category || '事实'
  const key = row.level || row.state || row.kind || ''
  return types[tab]?.[key] || key || '其他'
}

function detail(tab: Tab, row: Entry) {
  if (tab === 'deliveries') {
    const mode = row.mode === 'auto' ? '自动回复' : '手动发送'
    return mode + ' · ' + (row.id ?? '无编号')
  }
  if (tab === 'chats') return (row.message_count ?? 0).toLocaleString('zh-CN') + ' 条消息'
  return row.text || ''
}

function download(rows: Entry[], tab: Tab) {
  const file = new Blob([JSON.stringify(rows, null, 2)], { type: 'application/json' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(file)
  a.download = tabs[tab].label + '-' + stamp(new Date().toISOString()).replace(/\D/g, '') + '.json'
  a.click()
  window.setTimeout(() => URL.revokeObjectURL(a.href), 1000)
}

function itemUrl(tab: Tab, term: string, filter: string, scope: Scope | null, index: number) {
  const params = new URLSearchParams({ q: term.trim(), limit: String(PAGE), offset: String(index * PAGE) })
  if (tab === 'records') {
    return '/v1/records?' + new URLSearchParams({ q: term.trim(), limit: '200', chat: scope?.name ?? '' })
  }
  if (tab === 'deliveries') return '/v1/deliveries'
  if (tab === 'system') {
    if (filter) params.set('level', filter)
    return '/v1/logs?' + params
  }
  params.set('kind', tab)
  if (scope) params.set('chat', scope.id)
  return '/v1/archive?' + params
}

function useItems(url: string, refresh: number) {
  const [result, setResult] = useState<{ url: string; value?: Result; error?: string }>()
  const [busy, setBusy] = useState(true)
  const previousSearch = useRef('')
  useEffect(() => {
    let current = true
    setBusy(true)
    const query = new URL(url, location.href).searchParams.get('q') || ''
    const debounce = query !== '' && query !== previousSearch.current
    previousSearch.current = query
    const load = async () => {
      try {
        const value = await api<Result>(url)
        if (current) setResult({ url, value })
      } catch (err) {
        if (current) setResult({ url, error: err instanceof Error ? err.message : '记录读取失败' })
      } finally {
        if (current) setBusy(false)
      }
    }
    const timer = debounce ? window.setTimeout(load, 220) : undefined
    if (!debounce) void load()
    return () => {
      current = false
      window.clearTimeout(timer)
    }
  }, [url, refresh])
  return { busy: busy || result?.url !== url, ...(result?.url === url ? result : {}) }
}

function HistoryList({ page }: { page: Section }) {
  const [tab, setTab] = useState<Tab>(sections[page][0])
  const [term, setTerm] = useState('')
  const [scope, setScope] = useState<Scope | null>(null)
  const [filter, setFilter] = useState('')
  const [index, setIndex] = useState(0)
  const [refresh, setRefresh] = useState(0)
  const [copy, setCopy] = useState({ key: '', hint: '' })
  const [expanded, setExpanded] = useState('')
  const { busy, value, error } = useItems(itemUrl(tab, term, filter, scope, index), refresh)
  const current = tabs[tab]
  const local = tab === 'records' || tab === 'deliveries'
  const items = (value?.items ?? []).filter((row) => {
    if (!local) return true
    if (filter && filter !== (row.state || row.kind)) return false
    if (tab === 'deliveries' && term.trim()) {
      return [row.chat, row.id].some((field) =>
        String(field ?? '')
          .toLowerCase()
          .includes(term.trim().toLowerCase()),
      )
    }
    return true
  })
  const rows = local ? items.slice(index * PAGE, (index + 1) * PAGE) : items
  const [oldLogsOpen,setOldLogsOpen]=useState(false)
  const oldEmpty = (x:Entry) => tab==='system' && x.source==='memory' && x.text==='旧版自动抽取时没有可读消息，未生成记忆'
  const oldCount=rows.filter(oldEmpty).length
  const more = local ? items.length > (index + 1) * PAGE : value?.has_more
  const filtered = !!(term || scope || filter)
  const filterLabel = tab === 'records' ? '类型' : tab === 'deliveries' ? '状态' : '级别'
  const head =
    tab === 'system'
      ? ['模块', '级别', '事件']
      : tab === 'deliveries'
        ? ['会话', '状态', '发送方式与投递编号']
        : tab === 'chats'
          ? ['会话', '类型', '已归档']
          : ['会话', tab === 'messages' ? '发言人' : tab === 'facts' ? '类别' : '类型', '内容']

  function select(next: Tab, chat: Scope | null = null) {
    setTab(next)
    setTerm('')
    setFilter('')
    setScope(chat)
    setIndex(0)
    setExpanded('')
    setCopy({ key: '', hint: '' })
  }
  async function copyText(key: string, text: string) {
    try {
      await navigator.clipboard.writeText(text)
      setCopy({ key, hint: '已复制' })
    } catch {
      setCopy({ key: '', hint: '无法访问剪贴板，请选中文字手动复制。' })
    }
  }
  useEffect(() => {
    if (!copy.hint) return
    const timer = window.setTimeout(() => setCopy({ key: '', hint: '' }), 2400)
    return () => window.clearTimeout(timer)
  }, [copy])

  return (
    <div className="history-workspace">
      <section className="panel history-panel" aria-label={page === 'logs' ? '运行记录' : '消息与记忆'}>
        <div className="hist-top">
          <div className="hist-tabs" role="group" aria-label="记录来源">
            {sections[page].map((key) => {
              const { icon: Icon, label } = tabs[key]
              return (
                <button type="button" key={key} aria-pressed={tab === key} onClick={() => select(key)}>
                  <Icon size={16} />
                  {label}
                </button>
              )
            })}
          </div>
          <div className="hist-actions">
            {page === 'logs' && <a className="btn" href="#traces"><Activity size={15}/>消息处理追踪</a>}
            <button
              className="btn"
              type="button"
              title="刷新记录"
              aria-label="刷新记录"
              disabled={busy}
              onClick={() => setRefresh((n) => n + 1)}
            >
              <RefreshCw size={15} />
            </button>
            <button
              className="btn"
              type="button"
              title="导出当前页为 JSON"
              disabled={busy || !rows.length}
              onClick={() => download(rows, tab)}
            >
              <Download size={15} />
              导出本页
            </button>
          </div>
        </div>
        <div className="hist-tools">
          <label className="hist-search">
            <Search size={16} />
            <input
              className="input"
              type="search"
              placeholder={current.search}
              aria-label={current.search}
              maxLength={128}
              value={term}
              onChange={(e) => {
                setTerm(e.target.value)
                setIndex(0)
              }}
            />
          </label>
          {types[tab] && (
            <label className="hist-filter">
              <ListFilter size={15} />
              <select
                className="input"
                value={filter}
                aria-label={'筛选' + filterLabel}
                onChange={(e) => {
                  setFilter(e.target.value)
                  setIndex(0)
                }}
              >
                <option value="">全部{filterLabel}</option>
                {Object.entries(types[tab]!).map(([key, name]) => (
                  <option value={key} key={key}>
                    {name}
                  </option>
                ))}
              </select>
            </label>
          )}
          {scope && (
            <button
              className="hist-scope"
              type="button"
              aria-label={'取消筛选' + scope.name}
              onClick={() => {
                setScope(null)
                setIndex(0)
              }}
            >
              <span>{scope.name}</span>
              <X size={14} />
            </button>
          )}
          {tab === 'messages' && (
            <a
              className="link"
              href={'#history-sync' +
                (scope?.id.endsWith('@chatroom') ? '?chat=' + encodeURIComponent(scope.name) : '')}
            >
              查看分群补收 <ArrowUpRight size={14} />
            </a>
          )}
          <span className="hist-hint" role="status">
            {copy.hint ||
              (busy
                ? '读取中…'
                : tab === 'records'
                  ? '最近 200 条匹配记录'
                  : tab === 'messages'
                    ? '来源 · 微信历史库'
                    : tab === 'deliveries'
                      ? '最近 50 次投递'
                      : value?.tail_limited
                        ? '仅查询最近 4 MB 日志'
                        : '')}
          </span>
        </div>
        {tab === 'deliveries' && items.some((item) => item.state === 'uncertain') && (
          <div className="hist-alert">
            <CircleAlert size={16} />
            存在未确认的投递，请先在原群核对消息，避免重复发送。
          </div>
        )}
        {oldCount>0 && (
          <div className="hist-alert">
            <span>本页有 {oldCount} 条旧版空消息错误，原记录已保留。当前结果见 <a href="#memory">群记忆</a>。</span>
            {oldCount>1 && <button className="hist-toggle" type="button" aria-expanded={oldLogsOpen}
              onClick={()=>setOldLogsOpen(v=>!v)}>{oldLogsOpen?'收起重复记录':'展开本页全部'}</button>}
          </div>
        )}
        <div className="hist-list" aria-busy={busy}>
          <div className="hist-row hist-head" aria-hidden="true">
            {head.map((title) => (
              <span key={title}>{title}</span>
            ))}
            <span>北京时间</span>
            <span />
          </div>
          {rows.map((row, i) => {
            if (!oldLogsOpen && oldCount>1 && oldEmpty(row) && i!==rows.findIndex(oldEmpty)) return null
            const key = [tab, row.id, row.time, index, i].join('/')
            const status = row.level || row.state || (tab === 'records' ? row.kind : '') || ''
            const text = detail(tab, row)
            const name = row.chat || modules[row.source || ''] || row.source || '未命名'
            const canFilter = !scope && row.chat && (tab === 'records' || !!row.chat_id)
            const jump = tab === 'chats' ? 'messages' : tab
            const tone = ['failed', 'error'].includes(status)
              ? 'red'
              : ['uncertain', 'warning', 'pending'].includes(status)
                ? 'amber'
                : ['sent', 'confirmed', 'success'].includes(status)
                  ? 'green'
                  : ['draft', 'received'].includes(status)
                    ? 'blue'
                    : 'plain'
            const dateText = stamp(row.time)
            const long = text.length > 70 || text.split('\n').length > 2
            const target = tab === 'deliveries' ? String(row.id) : tab === 'chats' ? name : text
            return (
              <article key={key} className="hist-row hist-entry">
                {canFilter ? (
                  <button
                    className="hist-chat"
                    type="button"
                    title={tab === 'chats' ? '查看会话消息' : '只看此会话'}
                    onClick={() => select(jump, { id: row.chat_id || name, name })}
                  >
                    <span>{name}</span>
                    <ChevronRight size={13} />
                  </button>
                ) : (
                  <strong className="hist-name" title={name}>
                    {name}
                  </strong>
                )}
                <span className={'hist-tag hist-' + tone} title={badge(tab, row)}>
                  {status === 'received' ? (
                    <ArrowDownLeft size={13} />
                  ) : status === 'sent' ? (
                    <ArrowUpRight size={13} />
                  ) : status === 'draft' ? (
                    <FileText size={12} />
                  ) : null}
                  <span>{badge(tab, row)}</span>
                </span>
                <div className="hist-detail">
                  <span className={expanded === key || !long ? '' : 'hist-clamp'}>{text}</span>
                  {tab === 'records' && (status === 'draft' || status === 'sent') && (
                    <button
                      className="hist-toggle"
                      type="button"
                      onClick={() =>
                        restoreDraft(name, text).catch((e) => setCopy({ key: '', hint: e.message }))
                      }
                    >
                      恢复为草稿
                    </button>
                  )}
                  {long && (
                    <button
                      type="button"
                      className="hist-toggle"
                      aria-expanded={expanded === key}
                      onClick={() => setExpanded(expanded === key ? '' : key)}
                    >
                      {expanded === key ? '收起' : '展开'}
                    </button>
                  )}
                </div>
                <time dateTime={row.time} title={dateText}>
                  {dateText}
                </time>
                <button
                  type="button"
                  className="hist-copy"
                  disabled={!target}
                  aria-label="复制记录"
                  title={tab === 'deliveries' ? '复制投递编号' : '复制内容'}
                  onClick={() => void copyText(key, target)}
                >
                  {copy.key === key ? <Check size={16} /> : <Copy size={15} />}
                </button>
              </article>
            )
          })}
          {!rows.length && (
            <div className="hist-empty">
              {error ? <CircleAlert size={24} /> : <current.icon size={24} />}
              <strong>
                {busy ? '正在读取' : error || (filtered ? '没有匹配的记录' : '暂无' + current.label)}
              </strong>
              {!busy &&
                (error ? (
                  <button className="btn" onClick={() => setRefresh((n) => n + 1)}>
                    重新读取
                  </button>
                ) : filtered ? (
                  <button className="btn" onClick={() => select(tab)}>
                    清除筛选
                  </button>
                ) : (
                  <span>{current.empty}</span>
                ))}
            </div>
          )}
        </div>
        <footer className="hist-pages">
          <span>
            {rows.length ? '第 ' + (index * PAGE + 1) + '–' + (index * PAGE + rows.length) + ' 条' : ''}
            {local && items.length > 0 ? '  共 ' + items.length + ' 条' : ''}
          </span>
          <div>
            <button
              className="btn"
              type="button"
              aria-label="上一页"
              disabled={busy || !index}
              onClick={() => setIndex(index - 1)}
            >
              <ChevronLeft size={15} />
            </button>
            <span>第 {index + 1} 页</span>
            <button
              className="btn"
              type="button"
              aria-label="下一页"
              disabled={busy || !more}
              onClick={() => setIndex(index + 1)}
            >
              <ChevronRight size={15} />
            </button>
          </div>
        </footer>
      </section>
    </div>
  )
}

export function History({ page }: { page: Section }) {
  return <HistoryList key={page} page={page} />
}
