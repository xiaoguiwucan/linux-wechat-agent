import { useEffect, useRef, useState } from 'react'
import {
  ArrowUpRight,
  Brain,
  CheckCheck,
  ChevronLeft,
  ChevronRight,
  CircleHelp,
  Database,
  FileUp,
  History,
  Inbox,
  RefreshCw,
  Search,
  ShieldCheck,
  SlidersHorizontal,
} from 'lucide-react'
import { api, type Notify } from './api'
import { modes, SyncDialog, type SyncSettings } from './HistorySyncForms'
import { archiveNotices } from './historySource'
import './history-sync.css'

const route = () => new URLSearchParams(location.hash.split('?')[1]).get('chat') || ''
const limit = 12
const states = {
  idle: '待同步',
  running: '同步中',
  ready: '已核对',
  disabled: '已关闭',
  partial: '部分完成',
  waiting: '等待数据',
  error: '同步异常',
}
const sources = {
  desktop: '微信桌面',
  native: '聊天记录窗',
  archive: '微信历史库',
  recovery: '断线补收',
  export: '文件导入',
}
const kinds: Record<string, string> = {
  text: '文字',
  image: '图片',
  sticker: '表情',
  voice: '语音',
  video: '视频',
  link_or_file: '链接或文件',
}
const filters = [
  ['all', 'scanned', '全部记录', History],
  ['recovered', 'recovered', '已补收', Inbox],
  ['matched', 'matched', '已去重', CheckCheck],
  ['review', 'review', '待核对', CircleHelp],
] as const
type Phase = keyof typeof states
type Filter = (typeof filters)[number][0]
type Query = { chat: string; status: Filter; offset: number }
type Group = { chat: string; enabled: boolean; state: Phase; recovered: number; review: number }
type Item = {
  chat?: string
  id: string | number
  at: number
  sender: string
  text: string
  kind: string
  source: keyof typeof sources
  status: Exclude<Filter, 'all'>
  reason: string
}
type Progress = {
  state: Phase
  detail: string
  last_at: number
  next_at: number
  live_at: number
  archive_at: number
  desktop_at: number
  processed: number
  total: number
  scanned: number
  recovered: number
  matched: number
  review: number
  memory_count: number
  extracted_history_count?: number
  pending_history_count?: number
}
type Snapshot = {
  chat: string
  groups: Group[]
  source: { state: string; detail: string; archive_ready: boolean; archive_count: number; updated_at: number }
  settings: SyncSettings
  progress: Progress
  items: Item[]
  total: number
  offset: number
  limit: number
}
const number = (value: number) => value?.toLocaleString('zh-CN') ?? '—'
const beijing = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai',
  year: 'numeric',
  month: '2-digit',
  day: '2-digit',
  hourCycle: 'h23',
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
})
const time = (at: number) =>
  at > 0 && Number.isFinite(new Date(at * 1000).valueOf()) ? beijing.format(at * 1000) : '—'
// Qt time labels have minute precision. Avoid inventing a :00 seconds value.
const recordedTime = ({ at, source }: Item) =>
  source === 'archive' || source === 'export' ? time(at) : time(at).replace(/:\d{2}$/, '')
const problem = (e: unknown) => (e instanceof Error ? e.message : '读取失败，请核对工作台服务。')
function PhaseLabel({ state }: { state: Phase }) {
  return (
    <span className="hs-phase" data-state={state}>
      {states[state] || '状态未知'}
    </span>
  )
}

function Groups({
  groups,
  chat,
  choose,
  locked,
}: {
  groups: Group[]
  chat: string
  choose: (name: string) => void
  locked: boolean
}) {
  const [find, search] = useState('')
  const matching = groups.filter((g) => g.chat.toLowerCase().includes(find.trim().toLowerCase()))
  return (
    <aside className="hs-groups" aria-label="分群同步">
      <div className="hs-wide">
        <div className="hs-row">
          <h3>群聊</h3>
          <small>
            已开启 {groups.filter((g) => g.enabled).length} / {groups.length}
          </small>
        </div>
        <label className="hs-search">
          <Search size={15} />
          <input
            type="search"
            aria-label="搜索同步群组"
            placeholder="搜索群名"
            value={find}
            onChange={(e) => search(e.target.value)}
          />
        </label>
        <div className="hs-index">
          {matching.map((g) => (
            <button
              key={g.chat}
              type="button"
              disabled={locked}
              aria-pressed={g.chat === chat}
              onClick={() => choose(g.chat)}
            >
              <b title={g.chat}>{g.chat}</b>
              <span>
                <PhaseLabel state={g.enabled ? g.state : 'disabled'} />
                <small data-review={g.review > 0}>
                  {g.review ? number(g.review) + ' 待核对' : '补收 ' + number(g.recovered)}
                </small>
              </span>
            </button>
          ))}
          {find && !matching.length && <small>没有匹配的群聊</small>}
        </div>
        <a className="link" href="#groups">
          群组与成员 <ArrowUpRight size={14} />
        </a>
      </div>
      <select
        aria-label="同步群组"
        className="input"
        value={chat}
        disabled={locked || !groups.length}
        onChange={(e) => choose(e.target.value)}
      >
        {!groups.some((g) => g.chat === chat) && <option value={chat}>{chat || '选择群聊'}</option>}
        {groups.map((g) => (
          <option key={g.chat} value={g.chat}>
            {g.chat} · {states[g.enabled ? g.state : 'disabled']}
          </option>
        ))}
      </select>
    </aside>
  )
}

function Status({ data }: { data: Snapshot }) {
  const { progress: p, settings: config, source } = data
  const showProgress = config.enabled && config.mode !== 'desktop' && p.total > 0
  const issue =
    archiveNotices[source.state]?.[0] ||
    (source.state === 'error' ? '异常' : source.state === 'stale' ? '延迟' : '')
  const archive = issue ? '历史库 · ' + issue : source.archive_ready ? '历史库已接入' : '历史库待接入'
  return (
    <div className="hs-status">
      <div className="hs-progress">
        <strong>{p.detail || states[p.state]}</strong>
        <small>
          上次同步 {time(p.last_at)}
          {config.enabled && p.next_at > 0 && ' · 下次 ' + time(p.next_at)}
        </small>
      </div>
      {showProgress && (
        <div className="hs-bar">
          <span>
            历史库 · 近 {config.lookback_days} 天已核对 {number(p.processed)} / {number(p.total)}
          </span>
          <progress aria-label="历史库回看进度" max={p.total} value={p.processed} />
        </div>
      )}
      <details className="hs-sources">
        <summary>
          <span>
            <Database size={14} />
            {modes[config.mode]}
          </span>
          {config.mode !== 'desktop' && <span data-wait={!source.archive_ready || !!issue}>{archive}</span>}
          <span>
            <Brain size={14} />
            {config.memory_enabled ? '记忆索引 ' + number(p.memory_count) + ' 条' : '记忆写入已关'}
          </span>
          <span>来源详情</span>
        </summary>
        <div className="hs-evidence">
          <dl>
            <div>
              <dt>最近实时收信</dt>
              <dd>{time(p.live_at)}</dd>
            </div>
            <div>
              <dt>最近核对桌面</dt>
              <dd>{time(p.desktop_at)}</dd>
            </div>
            <div>
              <dt>最近核对历史库</dt>
              <dd>{time(p.archive_at)}</dd>
            </div>
            <div>
              <dt>本群可读历史库</dt>
              <dd>{source.archive_ready ? number(source.archive_count) + ' 条' : '待接入'}</dd>
            </div>
          </dl>
          {source.detail && <p>{source.detail}</p>}
          {source.updated_at > 0 && <p>数据源更新于 {time(source.updated_at)}（北京时间）</p>}
          {config.mode !== 'archive' && (
            <p>
              在微信中打开本群的「聊天记录」窗口，可核对已显示的消息。时间和相邻消息的顺序都与已有记录吻合时，可用于去重。单条同文不能确认发言人，无法核实的记录不写入记忆。
            </p>
          )}
          <p>
            历史库和桌面记录独立核对。桌面只能读取微信已加载的内容，已补收数量包含旧记录，不能据此推算所有漏收。
          </p>
          <p>
            本群已有 {number(p.memory_count)} 条补收文字写入记忆索引
            {(p.extracted_history_count || p.pending_history_count)
              ? ` · 后台事实提炼已处理 ${number(p.extracted_history_count || 0)} 条，待处理 ${number(p.pending_history_count || 0)} 条`
              : ''}
            ，后续提取的事实可在群记忆中核对。
          </p>
          <div>
            <a href="#services">服务状态 ↗</a>
            <a href={'#diagnostics?tab=recovery&chat=' + encodeURIComponent(data.chat)}>断线补收 ↗</a>
            <a href="#memory">群记忆 ↗</a>
          </div>
        </div>
      </details>
    </div>
  )
}

function RecordList({
  data,
  query,
  reading,
  page,
}: {
  data: Snapshot
  query: Query
  reading: boolean
  page: (offset: number) => void
}) {
  const { items, total, offset } = data
  const current = Math.floor(offset / limit) + 1
  return (
    <section className="hs-records" aria-label="核对明细">
      <header className="hs-row">
        <h3>{query.status === 'all' ? '核对明细' : filters.find(([k]) => k === query.status)?.[2] + '明细'}</h3>
        <small>北京时间 · 展开看原文</small>
      </header>
      <div className="hs-list" key={query.status + offset} aria-busy={reading}>
        {items.map((row) => (
          <details key={row.id}>
            <summary>
              <time>{recordedTime(row)}</time>
              <span className="hs-origin">{sources[row.source] || '其他来源'}</span>
              <span className="hs-desc">
                <b>{row.sender || '发言人待核实'}</b>
                <small>{row.reason || kinds[row.kind] || '记录'}</small>
              </span>
              <span className="hs-result" data-state={row.status}>
                {filters.find(([k]) => k === row.status)?.[2] || '未分类'}
              </span>
              <ChevronRight size={14} />
            </summary>
            <div>
              <p>{row.text || '未保存原文'}</p>
              <small>
                {kinds[row.kind] || '其他'}
                {row.reason && ' · ' + row.reason}
              </small>
            </div>
          </details>
        ))}
        {!items.length && (
          <p className="hs-blank">
            {reading
              ? '正在核对…'
              : query.status === 'all'
                ? data.settings.enabled
                  ? '暂无记录。请检查来源详情，或立即同步本群。'
                  : '在分群设置中开启历史同步后，可在这里查看核对结果。'
                : '本群暂无这一类记录。'}
          </p>
        )}
      </div>
      <footer className="hs-row">
        <small>共 {number(total)} 条</small>
        {total > limit && (
          <div>
            <button
              type="button"
              className="iconbtn"
              disabled={reading || offset === 0}
              aria-label="上一页记录"
              onClick={() => page(Math.max(0, offset - limit))}
            >
              <ChevronLeft size={15} />
            </button>
            {current} / {Math.ceil(total / limit)}
            <button
              type="button"
              className="iconbtn"
              disabled={reading || offset + limit >= total}
              aria-label="下一页记录"
              onClick={() => page(offset + limit)}
            >
              <ChevronRight size={15} />
            </button>
          </div>
        )}
      </footer>
    </section>
  )
}

export function HistorySync({ notify }: { notify: Notify }) {
  const [query, setQuery] = useState<Query>(() => ({ chat: route(), status: 'all', offset: 0 }))
  const [snapshot, show] = useState<{ data: Snapshot; status: Filter }>()
  const [dialog, open] = useState<'settings' | 'import'>()
  const [tick, reload] = useState(0)
  const [reading, setReading] = useState(true)
  const [running, setRunning] = useState(false)
  const [error, fail] = useState('')
  const [runError, failedRun] = useState('')
  const requested = useRef(false)
  const fallback = useRef('')
  const routeVersion = useRef(0)
  const checkUntil = useRef(0)
  const groups = snapshot?.data.groups || []
  const chat = query.chat || snapshot?.data.chat || ''
  const data = snapshot?.data.chat === chat && chat ? snapshot.data : undefined
  const current = snapshot?.status === query.status && data?.offset === query.offset
  const locked = running || reading || !!error
  const importable = !!data?.settings.enabled && data.settings.mode !== 'desktop'
  const choose = (chat: string) => {
    const hash = '#history-sync?chat=' + encodeURIComponent(chat)
    window.history.replaceState(window.history.state, '', hash)
    setQuery({ chat, status: 'all', offset: 0 })
  }
  useEffect(() => {
    const changed = () => {
      routeVersion.current++
      open(undefined)
      setQuery({ chat: route(), status: 'all', offset: 0 })
    }
    window.addEventListener('hashchange', changed)
    return () => window.removeEventListener('hashchange', changed)
  }, [])
  useEffect(() => {
    if (dialog || running) return
    let active = true,
      pending = false,
      timer = 0
    const read = async (fresh = false) => {
      if (pending || !active) return
      pending = true
      const target = query.chat || fallback.current
      const url =
        '/v1/history-sync?' +
        new URLSearchParams({
          chat: target,
          status: query.status,
          offset: String(query.offset),
          limit: String(limit),
        })
      let again = 15000
      window.clearTimeout(timer)
      if (fresh) setReading(true)
      try {
        const result = await api<Snapshot>(url)
        if (!active) return
        // Never display a different group's rows, settings or counts if the
        // requested title disappears, is renamed or is ambiguous.
        if (
          !Array.isArray(result.groups) ||
          (target && result.chat !== target) ||
          (result.chat &&
            (result.groups.filter((g) => g.chat === result.chat).length !== 1 ||
              !result.progress ||
              !result.settings ||
              !result.source ||
              !Array.isArray(result.items) ||
              result.items.some(
                (row) =>
                  (row.chat != null && row.chat !== result.chat) ||
                  (query.status !== 'all' && row.status !== query.status),
              )))
        ) {
          throw Error('返回的记录与本次查询不一致，请重新选择群聊。')
        }
        if (!target) fallback.current = result.chat
        if (query.offset && query.offset >= result.total) {
          setQuery({ ...query, offset: 0 })
          return
        }
        if (result.progress?.state === 'running' || checkUntil.current > Date.now()) again = 2500
        show({ data: result, status: query.status })
        fail('')
      } catch (e) {
        if (active) fail(problem(e))
      } finally {
        pending = false
        if (active) {
          setReading(false)
          timer = window.setTimeout(() => {
            if (!document.hidden) void read()
          }, again)
        }
      }
    }
    const wake = () => {
      if (!document.hidden) void read()
    }
    void read(true)
    document.addEventListener('visibilitychange', wake)
    return () => {
      active = false
      window.clearTimeout(timer)
      document.removeEventListener('visibilitychange', wake)
    }
  }, [query, tick, dialog, running])
  useEffect(() => {
    failedRun('')
  }, [query.chat])
  async function run() {
    if (requested.current || locked || !data?.settings.enabled || data.progress.state === 'running') return
    requested.current = true
    const original = routeVersion.current
    setRunning(true)
    failedRun('')
    try {
      await api('/v1/history-sync', { action: 'run', chat })
      if (routeVersion.current !== original) return
      checkUntil.current = Date.now() + 10000
      notify('已提交「' + chat + '」同步请求，历史消息不会触发回复')
      setQuery({ chat, status: 'all', offset: 0 })
    } catch (e) {
      if (routeVersion.current === original) failedRun(problem(e))
    } finally {
      requested.current = false
      setReading(true)
      setRunning(false)
    }
  }
  return (
    <section className="panel hs-board" aria-label="历史同步工作台">
      <Groups groups={groups} chat={chat} choose={choose} locked={running} />
      <div className="hs-main">
        <header className="hs-row hs-head">
          <div>
            <h2>{chat || '群聊记录'}</h2>
            {data && <PhaseLabel state={data.settings.enabled ? data.progress.state : 'disabled'} />}
          </div>
          <div className="hs-actions">
            <button
              className="iconbtn"
              title="刷新同步进度"
              aria-label="刷新同步进度"
              disabled={reading || running}
              onClick={() => reload((n) => n + 1)}
            >
              <RefreshCw size={16} className={reading ? 'spin' : ''} />
            </button>
            <button className="btn" disabled={locked || !data} onClick={() => open('settings')}>
              <SlidersHorizontal size={15} />
              分群设置
            </button>
            <button
              className="btn primary"
              onClick={run}
              disabled={locked || !data?.settings.enabled || data.progress.state === 'running'}
            >
              <RefreshCw size={15} className={running || data?.progress.state === 'running' ? 'spin' : ''} />
              {running ? '正在提交' : data?.progress.state === 'running' ? '同步中' : '立即同步'}
            </button>
          </div>
        </header>
        <p className="hs-safe">
          <ShieldCheck size={15} /> 历史消息只入库，不触发回复。实时接话按本群规则运行。
        </p>
        {error && (
          <p className="hs-error" role="alert">
            {error} {data && '下方为上次成功读取的结果。'}
            <button type="button" disabled={reading} onClick={() => reload((n) => n + 1)}>
              重试
            </button>
            <button
              type="button"
              onClick={() => {
                fallback.current = ''
                choose('')
              }}
            >
              重选群聊
            </button>
          </p>
        )}
        {runError && (
          <p className="hs-error" role="alert">
            {runError}
          </p>
        )}
        {data ? (
          <div key={chat}>
            <Status data={data} />
            <div
              className="hs-stats"
              role="group"
              aria-label="漏收与去重统计"
              data-large={data.progress.scanned >= 10000}
            >
              {filters.map(([status, key, label, Icon]) => (
                <button
                  type="button"
                  key={status}
                  data-state={status}
                  aria-pressed={query.status === status}
                  disabled={running}
                  onClick={() => setQuery({ chat, status, offset: 0 })}
                >
                  <span>
                    <Icon size={15} />
                    {label}
                  </span>
                  <strong>{number(data.progress[key])}</strong>
                </button>
              ))}
            </div>
            <div className="hs-note">
              <small id="hs-import-note">
                {importable
                  ? '补收含早期记录，未必是漏收。'
                  : '启用合并核对或历史库同步后可导入。'}
              </small>
              <button
                type="button"
                className="link"
                disabled={locked || !importable}
                aria-describedby="hs-import-note"
                onClick={() => open('import')}
              >
                <FileUp size={14} />
                导入记录
              </button>
            </div>
            {current ? (
              <RecordList
                data={data}
                query={query}
                reading={reading}
                page={(offset) => setQuery({ ...query, chat, offset })}
              />
            ) : (
              !error && <p className="hs-blank">正在核对明细…</p>
            )}
            {dialog && (
              <SyncDialog
                panel={dialog}
                chat={chat}
                settings={data.settings}
                close={(message) => {
                  open(undefined)
                  if (message) {
                    checkUntil.current = Date.now() + 10000
                    notify(message)
                    setReading(true)
                    failedRun('')
                    setQuery({ chat, status: 'all', offset: 0 })
                  }
                }}
              />
            )}
          </div>
        ) : (
          !error && (
            <div className="hs-blank" role="status">
              {reading ? '正在读取分群同步进度…' : '暂无可同步的群聊。请先核对群目录，排除重名会话。'}
              {!reading && (
                <a className="link" href="#groups">
                  核对群目录 <ArrowUpRight size={14} />
                </a>
              )}
            </div>
          )
        )}
      </div>
    </section>
  )
}
