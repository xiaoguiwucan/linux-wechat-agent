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
  audit: '诊断提醒',
}
const states: Record<string, string> = { ok: '正常', warn: '提醒', error: '错误', wait: '等待', skip: '跳过' }
type WindowStatus = { chat: string; status: string; detail: string }
type EventRow = WindowStatus & {
  id: number
  at: string
  sender: string
  stage: string
  elapsed_ms: number
  trace_id: string
  code?: string
  meta?: TraceMeta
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
      : state === 'error' || state === 'warn'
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

type TraceMeta = {
  decision_seq?: number
  reason?: string
  session_state?: string
  session_reason?: string
  lane?: string
  followup?: boolean
  continuity_kind?: string
  score?: number
  threshold?: number
  image_request?: boolean
  quote_target?: string
  recall_count?: number
  recall_sources?: string[]
  skill_id?: string
  skill_status?: string
  confirmed_by?: string
}
const notices: Record<string, string> = {
  direct_timeout: '@ 回复超时',
  image_skipped: '看图请求被跳过',
  image_unanswered: '图片未获回复',
  followup_skipped: '可能漏接追问',
  vision_slow: '识图偏慢',
  recall_failed: '记忆读取异常',
  delivery_uncertain: '送达待核对',
  duplicate_blocked: '已拦截重复投递',
}
const sessions: Record<string, string> = {
  idle: '未建立会话',
  started: '开启对话',
  engaged: '正在跟进',
  pending: '等待补充',
  interrupted: '对话中断',
  closed: '对话收尾',
  expired: '会话已过期',
}
const sources: Record<string, string> = {
  dialogue: '历史对话',
  fact: '事实',
  person: '成员画像',
  event: '事件',
  group: '群摘要',
  image: '图片描述',
}
const routes: Record<string, string> = { direct: '@ 本人', passive: '被动回复', active: '主动接话' }
const readLabel = (names: Record<string, string>, code?: string) =>
  code && Object.hasOwn(names, code) ? names[code] : ''
const alertName = (r: EventRow) => readLabel(notices, r.code) || '需要核对'
const scopeKey = (r: EventRow) =>
  // The server can return a partial history. Never join on a time or a sender.
  r.trace_id?.trim() ? JSON.stringify([r.chat, r.trace_id]) : keyFor(r)

type Category = 'missed' | 'slow' | 'recall' | 'delivery'
const categories: Record<Category, string> = {
  missed: '疑似漏回',
  slow: '识图偏慢',
  recall: '记忆异常',
  delivery: '投递核对',
}
const category = (r: EventRow): Category | undefined => {
  if (r.stage === 'recall' && r.status === 'error') return 'recall'
  if (r.stage === 'delivery' && r.status === 'error') return 'delivery'
  if (r.stage !== 'audit') return
  switch (r.code) {
    case 'direct_timeout':
    case 'image_skipped':
    case 'image_unanswered':
    case 'followup_skipped':
      return 'missed'
    case 'vision_slow':
      return 'slow'
    case 'recall_failed':
      return 'recall'
    case 'delivery_uncertain':
    case 'duplicate_blocked':
      return 'delivery'
  }
}

type Trail = ReturnType<typeof buildTrail>
function buildTrail(latestFirst: EventRow[]) {
  const steps = latestFirst.slice().reverse()
  const last = latestFirst[0]
  const delivered = latestFirst.find((r) => r.stage === 'delivery' && r.status === 'ok')
  const outcome = delivered || latestFirst.find((r) => r.stage === 'delivery') ||
    latestFirst.find((r) => r.stage === 'decision' && r.status === 'skip') ||
    latestFirst.find((r) => r.stage !== 'audit') || last
  const alerts = latestFirst.filter((r) => r.stage === 'audit')
  // The decision carries context and the later delivery carries the receipt.
  const meta = steps.reduce<TraceMeta>((acc, r) => ({ ...acc, ...r.meta }), {})
  const started = steps.find((x) => x.stage === 'receive')
  const span = started && delivered ? Date.parse(delivered.at) - Date.parse(started.at) : undefined
  return { steps, last, delivered, outcome, alerts, meta, span }
}
function indexTrails(rows: EventRow[]) {
  const batches = new Map<string, EventRow[]>()
  for (const row of rows) {
    const id = scopeKey(row)
    if (!batches.has(id)) batches.set(id, [])
    batches.get(id)!.push(row)
  }
  return new Map(Array.from(batches, ([id, items]) => [id, buildTrail(items)]))
}
function checks(row: EventRow) {
  if (row.code === 'vision_slow') return diagnose(row.chat, 'vision') + '&section=speed'
  if (row.code === 'recall_failed' || row.stage === 'recall') return diagnose(row.chat, 'recall')
  if (row.stage === 'audit' && category(row) !== 'delivery') return diagnose(row.chat, 'continuity')
  if (['vision', 'capture', 'awaiting_image'].includes(row.stage)) return diagnose(row.chat, 'vision')
  if (['decision', 'reply', 'delivery', 'audit'].includes(row.stage)) return diagnose(row.chat, 'habits')
  return diagnose(row.chat)
}

function Summary({ trail }: { trail: Trail }) {
  const { meta, span, delivered, alerts, last } = trail
  const validSeq = Number.isSafeInteger(meta.decision_seq) && Number(meta.decision_seq) > 0
  const proof = delivered?.meta?.confirmed_by
  const citation = proof === 'native_quote_echo'
    ? '引用已回显' + (meta.quote_target ? ' · ' + meta.quote_target : '')
    : meta.quote_target
      ? '目标为 ' + meta.quote_target + ' · 未确认引用'
      : proof === 'desktop_echo'
        ? '仅正文回显'
        : ''
  const sourcesUsed = [...new Set((meta.recall_sources ?? []).map((x) => readLabel(sources, x)).filter(Boolean))]
  const facts = [
    readLabel(routes, meta.lane),
    readLabel(sessions, meta.session_state),
    meta.followup ? '连续追问' : '',
    meta.image_request
      ? '看图提问'
      : readLabel({ visual: '追问图片', correction: '补充纠正', answer: '回答前问', semantic: '语义复核' }, meta.continuity_kind),
  ].filter(Boolean)
  const score = Number.isFinite(meta.score) && Number.isFinite(meta.threshold)
  const recall = Number.isFinite(meta.recall_count)
  const recallError = trail.steps.some((r) => category(r) === 'recall')
  const empty = !facts.length && !meta.reason && !meta.session_reason && !score && !citation && !recall &&
    !sourcesUsed.length && !meta.skill_id && span == null
  const chat = encodeURIComponent(last.chat)
  return (
    <>
      {alerts.length > 0 && (
        <div className="tr-audit" aria-label="本轮提醒">
          <AlertTriangle size={16} aria-hidden />
          <div>
            <strong>{[...new Set(alerts.map(alertName))].join(' · ')}</strong>
            <p>{delivered ? '本轮已有微信回显，核对后无需重发。' : alerts[0].detail}</p>
          </div>
        </div>
      )}
      {!empty && (
        <div className="tr-facts" aria-label="判断依据与回显">
          {facts.length > 0 && <strong>{facts.join(' · ')}</strong>}
          {meta.reason && <p>{meta.reason}</p>}
          {meta.session_reason && meta.session_reason !== meta.reason && <p>{meta.session_reason}</p>}
          <dl>
            {score && <div><dt>评分 / 门槛</dt><dd>{meta.score} / {meta.threshold}</dd></div>}
            {span != null && span >= 0 && <div><dt>收件至回显</dt><dd>{duration(span)}</dd></div>}
            {(recall || sourcesUsed.length > 0) && (
              <div><dt>记忆</dt><dd>
                {recall && (meta.recall_count === 0 ? (recallError ? '读取异常' : '命中 0 条') : '命中 ' + meta.recall_count + ' 条')}
                {recall && sourcesUsed.length > 0 && ' · '}{sourcesUsed.join('、')}
              </dd></div>
            )}
            {citation && <div><dt>微信</dt><dd>{citation}</dd></div>}
            {meta.skill_id && <div><dt>技能</dt><dd>
              {readLabel({ 'image-understanding': '图片理解', 'meme-sender': '表情包', 'official-account-reader': '公众号文章识别', 'web-search': '联网搜索' }, meta.skill_id) || meta.skill_id}
              {meta.skill_status && ' · ' + (readLabel({ success: '成功', failed: '失败', error: '异常', skipped: '跳过' }, meta.skill_status) || meta.skill_status)}
            </dd></div>}
          </dl>
        </div>
      )}
      {chat && (
        <a className="tr-conversation" href={'#automation?chat=' + chat + (validSeq ? '&decision=' + meta.decision_seq : '')}>
          {validSeq ? '打开本群会话 · 第 ' + meta.decision_seq + ' 次决策' : '查看本群会话'}
          <ArrowUpRight size={14} aria-hidden />
        </a>
      )}
    </>
  )
}

function Timing({ row, trail }: { row: EventRow; trail: Trail }) {
  const linked = trail.steps
  const peak = Math.max(1, ...linked.map((x) => x.elapsed_ms || 0))
  return (
    <section className="tr-timing" aria-label="处理过程">
      <div className="tr-heading">
        <h2>处理过程</h2>
        <a href={checks(row)}>
          检查本群设置 <ChevronRight size={14} />
        </a>
      </div>
      <p className="tr-target">
        <strong>{row.chat || '未记录群名'}</strong>
        {row.sender && ' · ' + row.sender}
        <time dateTime={row.at}>{stamp(row.at)}</time>
      </p>
      <Summary trail={trail} />
      <details className="tr-detail" open>
        <summary>阶段明细 · {linked.length} 项</summary>
        <ol aria-label="同一追踪的阶段">
          {linked.map((event) => (
            <li
              key={keyFor(event)}
              data-state={event.status}
              aria-current={event.id === row.id ? 'step' : undefined}
            >
              <div className="tr-step">
                <strong>{event.stage === 'audit' ? alertName(event) : stageLabel(event.stage)}</strong>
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
            <>仅展示已取回的同群同编号事件。横条按最慢阶段对比。<br />追踪编号 <code>{row.trace_id}</code></>
          ) : (
            '此事件未关联追踪编号，仅显示当前阶段。'
          )}
        </p>
      </details>
    </section>
  )
}
const initialAudit = () => new URLSearchParams(location.hash.split('?')[1]).get('filter') === 'audit'

export function Traces() {
  const [chat, pick] = useState(routeGroup)
  const [ruleNames, setRuleNames] = useState<string[]>([])
  const [observed, setObserved] = useState<string[]>([])
  const [auto, setAuto] = useState(true)
  const [reload, refresh] = useState(0)
  const [busy, setBusy] = useState(false)
  const [status, setStatus] = useState('')
  const [stage, setStage] = useState(() => initialAudit() ? 'audit' : '')
  const [pinned, pin] = useState('')
  const [limit, more] = useState(30)
  const [snapshot, show] = useState<Snapshot & { scope: string }>()
  const data = snapshot?.scope === chat ? snapshot : undefined
  const rows = data?.items ?? []
  const windows = data?.windows ?? []
  const [grouped, setGrouped] = useState(true)
  const [showWindows, setShowWindows] = useState<boolean>()
  const ready = windows.filter((w) => w.status === 'ok').length
  const expanded = showWindows ?? (ready < windows.length)
  const [audit, setAudit] = useState<Category | ''>('')
  const trails = useMemo(() => indexTrails(rows), [rows])
  const counts = useMemo(() => {
    const n = { missed: 0, slow: 0, recall: 0, delivery: 0 }
    for (const { steps } of trails.values()) {
      for (const key of new Set(steps.map(category))) if (key) n[key]++
    }
    return n
  }, [trails])
  const key = grouped ? scopeKey : keyFor
  const matched = useMemo(() => {
    const seen = new Set<string>()
    return rows.filter((r) => {
      if ((stage && r.stage !== stage) || (status && r.status !== status) || (audit && category(r) !== audit))
        return false
      if (!grouped) return true
      const id = scopeKey(r)
      if (seen.has(id)) return false
      seen.add(id)
      return true
    })
  }, [rows, stage, status, grouped, audit])
  const selected = matched.find((r) => key(r) === pinned) ?? matched[0]
  const errors = rows.filter((r) => r.status === 'error').length
  function resetList() {
    pin('')
    more(30)
  }
  function choose(name: string, notices = false) {
    setShowWindows(undefined)
    pick(name)
    resetList()
    setStatus('')
    setStage(notices ? 'audit' : '')
    setAudit('')
  }
  useEffect(() => {
    const hash = () => {
      if (location.hash.split('?')[0] === '#traces') choose(routeGroup(), initialAudit())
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
              setAudit('')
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
              setAudit('')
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
            {windows.length > 0 && (
              <button
                className="tr-expand"
                type="button"
                aria-controls="tr-groups"
                aria-expanded={expanded}
                onClick={() => setShowWindows(!expanded)}
              >
                已核对 {ready}/{windows.length}
                <ChevronRight size={14} />
              </button>
            )}
          </h2>
          <a href={diagnose(chat)}>
            <Settings2 size={15} />
            监听与追踪设置
          </a>
        </div>
        {windows.length ? (
          <ul id="tr-groups" hidden={!expanded}>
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
      <div className="tr-alerts" aria-label="异常筛选" role="group">
        {(Object.keys(categories) as Category[]).map((id) => (
          <button
            key={id}
            type="button"
            aria-pressed={id === audit}
            data-flag={counts[id] > 0}
            onClick={() => {
              setAudit(id === audit ? '' : id)
              setStage('')
              setStatus('')
              resetList()
            }}
          >
            {categories[id]} <b>{data ? counts[id] : '—'}</b>
          </button>
        ))}
        <small>按已加载的追踪编号去重 · 提醒仅供复核</small>
      </div>
      <div className="panel tr-board">
        <section className="tr-events" aria-label="最近处理事件">
          <div className="tr-heading">
            <h2>
              <Activity size={17} />
              {grouped ? '处理记录' : '最近事件'} <span>{matched.length} 条</span>
            </h2>
            <button
              type="button"
              className="tr-mode"
              aria-pressed={!grouped}
              onClick={() => { setGrouped(!grouped); resetList() }}
            >
              逐条事件
            </button>
            <button
              className="tr-errors"
              type="button"
              aria-pressed={status === 'error'}
              onClick={() => {
                setAudit('')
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
              {matched.slice(0, limit).map((row) => {
                const trail = trails.get(scopeKey(row))!
                const summary = grouped && !stage && !status && !audit
                const event = summary ? trail.outcome : row
                const flag = grouped && trail.alerts[0]
                const title = event.stage === 'audit'
                  ? alertName(event)
                  : summary && trail.delivered
                    ? '已确认送达'
                    : stageLabel(event.stage)
                return (
                  <li key={key(row)}>
                    <button type="button" aria-pressed={row === selected} onClick={() => pin(key(row))}>
                      <div>
                        <strong>{title}</strong>
                        <State state={event.status} />
                        {flag && event.stage !== 'audit' && <b className="tr-flag">{alertName(flag)}</b>}
                        <span>{summary && trail.span != null && trail.span >= 0
                          ? '共 ' + duration(trail.span)
                          : grouped ? trail.steps.length + ' 项' : duration(row.elapsed_ms)}</span>
                      </div>
                      <span className="tr-meta">
                        <time dateTime={row.at}>{stamp(row.at)}</time>
                        {!chat && row.chat && ' · ' + row.chat}
                        {row.sender && ' · ' + row.sender}
                      </span>
                      <p>{(summary && trail.meta.reason) || event.detail || '没有附加说明'}</p>
                    </button>
                  </li>
                )
              })}
            </ol>
          ) : (
            <div className="tr-empty" role="status">
              {!data
                ? '正在读取追踪…'
                : stage || status || audit
                  ? '没有符合筛选的事件。'
                  : data.error
                    ? '未取到事件。'
                    : '暂无追踪事件。请确认已开启本群追踪，并等待新消息。'}
              {(stage || status || audit) && (
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    setStatus('')
                    setStage('')
                    setAudit('')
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
          <Timing key={scopeKey(selected)} row={selected} trail={trails.get(scopeKey(selected))!} />
        ) : (
          <div className="tr-empty">选择一条事件查看处理过程</div>
        )}
      </div>
    </div>
  )
}
