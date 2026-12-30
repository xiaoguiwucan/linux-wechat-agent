import { useEffect, useMemo, useState } from 'react'
import {
  Activity,
  AlertTriangle,
  ArrowUpRight,
  CheckCircle2,
  ChevronRight,
  CircleDashed,
  Clock3,
  Filter,
  Monitor,
  PauseCircle,
  RefreshCw,
  Settings2,
} from 'lucide-react'
import { api } from './api'
import './traces.css'

const stages: Record<string, string> = {
  window: '群窗口',
  receive: '接收消息',
  merge: '合并消息',
  awaiting_image: '等候补图',
  capture: '获取原图',
  vision: '图片分析',
  recall: '记忆召回',
  decision: '接话判断',
  reply: '生成回复',
  delivery: '微信投递',
}
const states: Record<string, string> = { ok: '正常', error: '错误', wait: '等待', skip: '跳过' }
type WindowStatus = { chat: string; status: string; detail: string }
type EventRow = WindowStatus & {
  id: number
  at: string
  sender: string
  stage: string
  elapsed_ms: number
  trace_id: string
}
type Snapshot = { items: EventRow[]; windows: WindowStatus[]; stamp?: string; error?: string }

const clock = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai',
  month: '2-digit',
  day: '2-digit',
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
  hourCycle: 'h23',
})
const stamp = (at: string) => (Number.isFinite(Date.parse(at)) ? clock.format(new Date(at)) : '时间未记录')
function duration(ms: number) {
  if (!Number.isFinite(ms) || ms < 0) return '—'
  return ms < 1000 ? ms + ' 毫秒' : Number((ms / 1000).toFixed(2)) + ' 秒'
}
const statusLabel = (s: string) => (Object.hasOwn(states, s) ? states[s] : '未确认')
const stageLabel = (s: string) => (Object.hasOwn(stages, s) ? stages[s] : s || '其他阶段')
const routeGroup = () => new URLSearchParams(location.hash.split('?')[1]).get('chat') || ''
const diagnose = (chat: string, tab = 'queue') =>
  '#diagnostics?' + new URLSearchParams({ tab, ...(chat ? { chat } : {}) })
const keyFor = (r: EventRow) => JSON.stringify([r.chat, r.id, r.at])
const timeNow = () => new Date().toLocaleTimeString('zh-CN', { hour12: false, timeZone: 'Asia/Shanghai' })

function State({ state }: { state: string }) {
  const Icon =
    state === 'ok'
      ? CheckCircle2
      : state === 'error'
        ? AlertTriangle
        : state === 'skip'
          ? PauseCircle
          : state === 'wait'
            ? Clock3
            : CircleDashed
  return (
    <span className="tr-state" data-state={state}>
      <Icon size={14} aria-hidden="true" />
      {statusLabel(state)}
    </span>
  )
}

function Timing({ row, rows }: { row: EventRow; rows: EventRow[] }) {
  // Never correlate nearby events using sender, timestamp or a missing trace id.
  const linked = row.trace_id?.trim()
    ? rows.filter((x) => x.chat === row.chat && x.trace_id === row.trace_id).reverse()
    : [row]
  const peak = Math.max(1, ...linked.map((x) => x.elapsed_ms || 0))
  const tab = ['vision', 'capture', 'awaiting_image'].includes(row.stage)
    ? 'vision'
    : row.stage === 'recall'
      ? 'recall'
      : ['decision', 'reply', 'delivery'].includes(row.stage)
        ? 'habits'
        : 'queue'
  return (
    <section className="tr-timing" aria-label="处理过程">
      <div className="tr-heading">
        <h2>处理过程</h2>
        <a href={diagnose(row.chat, tab)}>
          检查本群设置 <ChevronRight size={14} />
        </a>
      </div>
      <strong>{row.chat || '未记录群名'}</strong>
      <p className="tr-meta">
        {row.sender || '发言人未记录'} · {stamp(row.at)}
      </p>
      <ol aria-label="同一追踪的阶段">
        {linked.map((event) => (
          <li
            key={keyFor(event)}
            data-state={event.status}
            aria-current={event.id === row.id ? 'step' : undefined}
          >
            <div className="tr-step">
              <strong>{stageLabel(event.stage)}</strong>
              <State state={event.status} />
              <span>{duration(event.elapsed_ms)}</span>
            </div>
            {event.elapsed_ms > 0 && (
              <div className="tr-track" aria-hidden="true">
                <i style={{ width: (event.elapsed_ms / peak) * 100 + '%' }} />
              </div>
            )}
            <p>{event.detail || '没有附加说明'}</p>
            <time dateTime={event.at}>{stamp(event.at)}</time>
          </li>
        ))}
      </ol>
      <p className="tr-meta">
        {row.trace_id?.trim() ? (
          <>
            仅展示已取回的同群同编号事件。横条按最慢阶段对比。
            <br />
            追踪编号 <code>{row.trace_id}</code>
          </>
        ) : (
          '此事件未关联追踪编号，仅显示当前阶段。'
        )}
      </p>
    </section>
  )
}

export function Traces() {
  const [chat, pick] = useState(routeGroup)
  const [ruleNames, setRuleNames] = useState<string[]>([])
  const [observed, setObserved] = useState<string[]>([])
  const [auto, setAuto] = useState(true)
  const [reload, refresh] = useState(0)
  const [busy, setBusy] = useState(false)
  const [status, setStatus] = useState('')
  const [stage, setStage] = useState('')
  const [pinned, pin] = useState('')
  const [limit, more] = useState(30)
  const [snapshot, show] = useState<Snapshot & { scope: string }>()
  const data = snapshot?.scope === chat ? snapshot : undefined
  const rows = data?.items ?? []
  const windows = data?.windows ?? []
  const matched = useMemo(
    () => rows.filter((r) => (!stage || r.stage === stage) && (!status || r.status === status)),
    [rows, stage, status],
  )
  const selected = matched.find((r) => keyFor(r) === pinned) ?? matched[0]
  const errors = rows.filter((r) => r.status === 'error').length
  function resetList() {
    pin('')
    more(30)
  }
  function choose(name: string) {
    pick(name)
    resetList()
    setStatus('')
    setStage('')
  }
  useEffect(() => {
    const hash = () => {
      if (location.hash.split('?')[0] === '#traces') choose(routeGroup())
    }
    window.addEventListener('hashchange', hash)
    return () => window.removeEventListener('hashchange', hash)
  }, [])
  useEffect(() => {
    let valid = true
    api<{ rules: { chat: string }[] }>('/v1/rules')
      .then((v) => {
        if (valid) setRuleNames(v.rules.map((r) => r.chat))
      })
      .catch(() => {
        /* Events and window snapshots still supply usable filters. */
      })
    return () => {
      valid = false
    }
  }, [reload])
  useEffect(() => {
    let valid = true,
      reading = false
    async function read() {
      if (!valid || reading || document.hidden) return
      reading = true
      setBusy(true)
      try {
        const res = await api<Snapshot>('/v1/traces' + (chat ? '?chat=' + encodeURIComponent(chat) : ''))
        if (!valid) return
        const belongs = (x: WindowStatus) => !chat || x.chat === chat
        const items = res.items.filter(belongs),
          windows = (res.windows ?? []).filter(belongs)
        if (!chat) setObserved(Array.from(new Set([...items, ...windows].map((r) => r.chat))))
        show({ scope: chat, items, windows, stamp: timeNow() })
      } catch (e) {
        if (valid)
          show((old) => ({
            ...(old?.scope === chat ? old : { items: [], windows: [] }),
            scope: chat,
            error: e instanceof Error ? e.message : '追踪读取失败',
          }))
      } finally {
        reading = false
        if (valid) setBusy(false)
      }
    }
    void read()
    const timer = auto ? window.setInterval(read, 5000) : undefined
    if (auto) document.addEventListener('visibilitychange', read)
    return () => {
      valid = false
      window.clearInterval(timer)
      document.removeEventListener('visibilitychange', read)
    }
  }, [chat, auto, reload])
  const groupList = Array.from(new Set([...ruleNames, ...observed, chat])).filter(Boolean)
  return (
    <div className="trace-page">
      <section className="panel tr-tools" aria-label="筛选消息处理事件">
        <label>
          <Filter size={15} />
          群聊
          <select
            value={chat}
            aria-label="追踪群聊"
            onChange={(e) => {
              const name = e.currentTarget.value
              choose(name)
              window.history.replaceState(
                window.history.state,
                '',
                name ? '#traces?chat=' + encodeURIComponent(name) : '#traces',
              )
            }}
          >
            <option value="">全部群聊</option>
            {groupList.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </select>
        </label>
        <label>
          阶段
          <select
            aria-label="处理阶段"
            value={stage}
            onChange={(e) => {
              setStage(e.target.value)
              resetList()
            }}
          >
            <option value="">全部阶段</option>
            {Object.entries(stages).map(([k, title]) => (
              <option key={k} value={k}>
                {title}
              </option>
            ))}
          </select>
        </label>
        <label>
          结果
          <select
            aria-label="处理结果"
            value={status}
            onChange={(e) => {
              setStatus(e.target.value)
              resetList()
            }}
          >
            <option value="">全部结果</option>
            {Object.entries(states).map(([k, title]) => (
              <option key={k} value={k}>
                {title}
              </option>
            ))}
          </select>
        </label>
        <div className="tr-actions">
          <label>
            <input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} />每 5 秒刷新
          </label>
          <button
            type="button"
            className="btn"
            onClick={() => refresh((n) => n + 1)}
            disabled={busy}
            aria-label="刷新追踪"
          >
            <RefreshCw size={15} className={busy ? 'spin' : ''} />
            刷新
          </button>
        </div>
      </section>
      {data?.error && (
        <div className="panel tr-error" role="alert">
          <AlertTriangle size={16} />
          <span>
            {data.error}
            {data.stamp && '。下方仍显示上次更新的记录。'}
          </span>
          <button type="button" onClick={() => refresh((n) => n + 1)} disabled={busy}>
            重试
          </button>
        </div>
      )}
      <section className="panel tr-windows" aria-label="群窗口状态">
        <div className="tr-heading">
          <h2>
            <Monitor size={17} />
            群窗口
          </h2>
          <a href={diagnose(chat)}>
            <Settings2 size={15} />
            监听与追踪设置
          </a>
        </div>
        {windows.length ? (
          <ul>
            {windows.map((w) => (
              <li key={w.chat}>
                <div>
                  <strong>{w.chat}</strong>
                  <State state={w.status} />
                </div>
                <p>{w.detail || '没有附加说明'}</p>
                <a href={diagnose(w.chat)}>
                  本群调度 <ArrowUpRight size={13} />
                </a>
              </li>
            ))}
          </ul>
        ) : (
          <p className="tr-meta">{data ? '暂无独立群窗口记录。' : '正在读取窗口状态…'}</p>
        )}
      </section>
      <div className="panel tr-board">
        <section className="tr-events" aria-label="最近处理事件">
          <div className="tr-heading">
            <h2>
              <Activity size={17} />
              最近事件 <span>{matched.length} 条</span>
            </h2>
            <button
              className="tr-errors"
              type="button"
              aria-pressed={status === 'error'}
              onClick={() => {
                setStatus(status === 'error' ? '' : 'error')
                setStage('')
                resetList()
              }}
            >
              <AlertTriangle size={14} />
              错误 {errors}
            </button>
          </div>
          <p className="tr-meta">{data?.stamp && '北京时间 ' + data.stamp + ' 更新 · '}不记录消息正文</p>
          {matched.length ? (
            <ol aria-label="事件列表">
              {matched.slice(0, limit).map((row) => (
                <li key={keyFor(row)}>
                  <button type="button" aria-pressed={row === selected} onClick={() => pin(keyFor(row))}>
                    <div>
                      <strong>{stageLabel(row.stage)}</strong>
                      <State state={row.status} />
                      <span>{duration(row.elapsed_ms)}</span>
                    </div>
                    <span className="tr-meta">
                      <time dateTime={row.at}>{stamp(row.at)}</time>
                      {!chat && row.chat && ' · ' + row.chat}
                      {row.sender && ' · ' + row.sender}
                    </span>
                    <p>{row.detail || '没有附加说明'}</p>
                  </button>
                </li>
              ))}
            </ol>
          ) : (
            <div className="tr-empty" role="status">
              {!data
                ? '正在读取追踪…'
                : stage || status
                  ? '没有符合筛选的事件。'
                  : data.error
                    ? '未取到事件。'
                    : '暂无追踪事件。请确认已开启本群追踪，并等待新消息。'}
              {(stage || status) && (
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    setStatus('')
                    setStage('')
                    resetList()
                  }}
                >
                  清除筛选
                </button>
              )}
            </div>
          )}
          {matched.length > limit && (
            <button className="btn tr-more" type="button" onClick={() => more((n) => n + 30)}>
              加载更多
            </button>
          )}
        </section>
        {selected ? (
          <Timing row={selected} rows={rows} />
        ) : (
          <div className="tr-empty">选择一条事件查看处理过程</div>
        )}
      </div>
    </div>
  )
}
