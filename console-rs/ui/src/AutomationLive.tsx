import { useEffect, useState } from 'react'
import { BrainCircuit, ChevronDown, Clock3, Layers3, ListChecks, ShieldCheck } from 'lucide-react'
import { api, timeLabel } from './api'
import type { Decision } from './Automation'
import './automation-live.css'

type QueueItem = {
  chat: string
  parts: number
  remaining_ms: number
  elapsed_ms: number
  wait_ms: number
  reason: string
}
type Snapshot = {
  chat: string
  item?: QueueItem
  version?: string
  failed?: boolean
}
type MergeFeed = { items: QueueItem[]; versions: Record<string, string> }

// A lightweight memory-only snapshot. Never re-fetch the 60-row history on
// every tick, and never show a previous group's queue during a group change.
export function useMergeFeed(chat: string) {
  const [snapshot, setSnapshot] = useState<Snapshot>({ chat: '' })
  useEffect(() => {
    if (!chat) return
    let active = true,
      reading = false,
      timer = 0
    async function read() {
      window.clearTimeout(timer)
      if (reading || document.hidden || !active) return
      reading = true
      let delay = 1000
      try {
        const { items, versions } = await api<MergeFeed>('/v1/merge-queue')
        if (!active || document.hidden) return
        const item = items.find((entry) => entry.chat === chat)
        const version = versions && Object.hasOwn(versions, chat) ? versions[chat] : undefined
        setSnapshot((last) =>
          last.chat === chat && !last.failed && !last.item && !item && version === last.version
            ? last
            : { chat, item, version },
        )
      } catch {
        if (active) setSnapshot((last) => (last.chat === chat && last.failed ? last : { chat, failed: true }))
        delay = 6000
      } finally {
        reading = false
        if (active && !document.hidden) timer = window.setTimeout(read, delay)
      }
    }
    void read()
    document.addEventListener('visibilitychange', read)
    return () => {
      active = false
      window.clearTimeout(timer)
      document.removeEventListener('visibilitychange', read)
    }
  }, [chat])
  return snapshot.chat === chat ? snapshot : undefined
}

// Recompute against a deadline after tab suspension instead of decrementing
// a counter. Only this small component ticks, and only while time remains.
function useRemaining(deadline: number, step: number) {
  const [now, setNow] = useState(Date.now)
  useEffect(() => {
    let timer = 0
    function tick() {
      window.clearTimeout(timer)
      if (document.hidden) return
      const now = Date.now()
      setNow(now)
      if (deadline > now) timer = window.setTimeout(tick, Math.min(step, deadline - now))
    }
    tick()
    document.addEventListener('visibilitychange', tick)
    return () => {
      window.clearTimeout(timer)
      document.removeEventListener('visibilitychange', tick)
    }
  }, [deadline, step])
  return Math.max(0, deadline - now)
}

export function LiveMerge({ item }: { item: QueueItem }) {
  const [deadline] = useState(() => Date.now() + Math.max(0, item.remaining_ms))
  const left = useRemaining(deadline, 100)
  const total = Math.max(item.wait_ms, item.remaining_ms, 1)
  return (
    <div className="al-queue" aria-label="本群正在合并" role="group">
      <span>
        <Layers3 size={17} aria-hidden="true" />
        正在合并 {item.parts} 条
      </span>
      <span>{item.reason}</span>
      <progress aria-label="本轮合并等待进度" value={total - left} max={total} />
      <strong role="timer">
        {left ? '还等 ' + (Math.ceil(left / 100) / 10).toFixed(1) + ' 秒' : '等待核对'}
      </strong>
    </div>
  )
}

const duration = (sec: number) =>
  sec >= 60 ? Math.floor(sec / 60) + ' 分 ' + String(sec % 60).padStart(2, '0') + ' 秒' : sec + ' 秒'

function ExpiryClock({ expires, task }: { expires: string; task: boolean }) {
  const seconds = Math.ceil(useRemaining(Date.parse(expires), 1000) / 1000)
  return (
    <time
      className="al-clock"
      data-expired={!seconds}
      dateTime={expires}
      title={'本轮时限至 ' + timeLabel(expires)}
      role="timer"
    >
      <Clock3 size={14} aria-hidden="true" />
      {task ? '任务' : '会话'}
      {seconds ? '剩余 ' + duration(seconds) : '已过期'}
    </time>
  )
}

export function SessionClock({
  decision: d,
  current = false,
  simulation = false,
}: {
  decision: Decision
  current?: boolean
  simulation?: boolean
}) {
  const end = d.session_expires_at
  const task = !!d.task_goal
  if (simulation) return d.session_ttl ? <span>模拟保留 {duration(d.session_ttl)}</span> : null
  if (!end || !Number.isFinite(Date.parse(end))) return null
  return current ? (
    <ExpiryClock expires={end} task={task} key={end} />
  ) : (
    <time dateTime={end}>当轮时限至 {timeLabel(end)}</time>
  )
}

export function TaskSummary({ decision: d }: { decision: Decision }) {
  const constraints = d.task_constraints?.filter(Boolean) ?? []
  if (!(d.task_goal || d.task_topic || constraints.length)) return null
  return (
    <details className="al-task">
      <summary>
        <ListChecks size={18} aria-hidden="true" />
        <strong>本轮任务</strong>
        <span>{constraints.length} 项条件</span>
        <ChevronDown size={15} aria-hidden="true" />
      </summary>
      <dl>
        {d.task_topic && (
          <div>
            <dt>话题</dt>
            <dd>{d.task_topic}</dd>
          </div>
        )}
        {d.task_goal && (
          <div>
            <dt>目标</dt>
            <dd>{d.task_goal}</dd>
          </div>
        )}
        {constraints.length > 0 && (
          <div>
            <dt>条件</dt>
            <dd>
              <ul>
                {constraints.map((line, i) => (
                  <li key={i}>{line}</li>
                ))}
              </ul>
            </dd>
          </div>
        )}
      </dl>
    </details>
  )
}

export function percentage(d: Decision) {
  const n = d.confidence
  if (
    typeof n !== 'number' ||
    !Number.isFinite(n) ||
    n < 0 ||
    n > 100 ||
    d.reason?.includes('语义判断不可用') ||
    (n === 0 && d.source !== 'semantic')
  )
    return undefined
  return Math.round(n <= 1 ? n * 100 : n)
}

export function TurnAnalysis({ decision: d, simulation }: { decision: Decision; simulation: boolean }) {
  const direct = d.lane === 'direct' || d.cooldown_kind === 'direct'
  const model = d.source === 'semantic'
  const pct = model ? percentage(d) : undefined
  const unavailable = model && d.reason?.includes('语义判断不可用')
  const object = { assistant: '问助手', group: '问全群', other: '问其他成员', unclear: '对象未确定' }[
    d.addressee ?? ''
  ]
  const topic = { same: '延续话题', new: '新话题', unclear: '话题未确定' }[d.topic ?? '']
  const signals = [object, topic].filter(Boolean).join(' · ')
  const semantic = model || d.semantic_candidate || d.semantic_reason
  const target = d.merge_target_ms
  return (
    <>
      {simulation && <TaskSummary decision={d} />}
      {direct ? (
        <div className="al-direct">
          <ShieldCheck size={16} aria-hidden="true" />
          明确 @ 本人优先，跳过两类限频。仍核对成员权限和投递条件。
        </div>
      ) : semantic ? (
        <section className="al-model" aria-label="语义判断过程">
          <div className="al-label">
            <BrainCircuit size={16} aria-hidden="true" />
            <strong>{unavailable ? '语义判断不可用' : model ? '模型已判断' : '符合语义判断条件'}</strong>
            {pct != null && (
              <span className="al-confidence">
                <meter aria-label="语义置信度" min={0} max={100} value={pct} />
                {pct}% 置信度
              </span>
            )}
          </div>
          {d.semantic_reason && <p>{d.semantic_reason}</p>}
          {model && !unavailable && signals && <p>判断结果 · {signals}</p>}
          {!model && <p>{simulation ? '本次模拟没有调用语义模型。' : '未记录模型结果。'}</p>}
        </section>
      ) : null}
      {d.merge_reason && (
        <div className="al-merge">
          <Layers3 size={14} aria-hidden="true" />
          <span>
            {d.merge_reason}
            {typeof target === 'number' && target > 0 ? ' · 目标 ' + target / 1000 + ' 秒' : ''}
          </span>
        </div>
      )}
    </>
  )
}
