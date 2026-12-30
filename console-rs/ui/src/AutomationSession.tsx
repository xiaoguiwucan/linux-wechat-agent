import { useEffect, useRef, useState } from 'react'
import {
  ArrowDownToLine,
  AtSign,
  BadgeCheck,
  CircleDashed,
  CirclePause,
  CircleX,
  FilePenLine,
  Layers3,
  MessageCircleMore,
  MessagesSquare,
  Play,
  RefreshCw,
  SlidersHorizontal,
  Sparkles,
  Timer,
  UsersRound,
} from 'lucide-react'
import { api, timeLabel } from './api'
import type { Decision } from './Automation'
import { LiveMerge, SessionClock, TaskSummary, TurnAnalysis, useMergeFeed } from './AutomationLive'
import { GroupTurn, type GroupDecision } from './GroupConversation'
import './automation-session.css'

export type DecisionDetails = GroupDecision & {
  sender?: string
  message?: string
  parts?: string[]
  greeting_fallback?: boolean
  late_image?: boolean
  direct_retries?: number
  delivery_reason?: string
  merge_wait_ms?: number
  merge_target_ms?: number
  merge_reason?: string
  task_topic?: string
  task_goal?: string
  task_constraints?: string[]
  semantic_candidate?: boolean
  semantic_reason?: string
  session_ttl?: number
  session_state?: 'idle' | 'started' | 'engaged' | 'pending' | 'closed' | 'interrupted' | 'expired'
  session_reason?: string
  session_expires_at?: string
  help_request?: boolean
  cooldown_kind?: 'direct' | 'passive' | 'normal' | 'help' | 'busy'
  cooldown_seconds?: number
  cooldown_remaining?: number
  limited?: boolean
  delivery?: 'confirmed' | 'draft' | 'skipped' | 'failed' | 'pending' | 'cancelled' | 'uncertain'
}
const states = {
  idle: '未建立会话',
  started: '开启对话',
  engaged: '正在跟进',
  pending: '等待补充',
  closed: '对话收尾',
  interrupted: '对话中断',
  expired: '会话已过期',
}
const kinds = {
  direct: '免冷却',
  passive: '被动间隔',
  normal: '常规间隔',
  help: '求助优先',
  busy: '群聊繁忙',
}
const delivery = {
  confirmed: { title: '已确认发送', icon: BadgeCheck, tone: 'reply' },
  draft: { title: '已生成草稿', icon: FilePenLine, tone: 'draft' },
  skipped: { title: '已跳过', icon: CirclePause, tone: 'quiet' },
  failed: { title: '投递失败', icon: CircleX, tone: 'alert' },
  pending: { title: '待确认', icon: CircleDashed, tone: 'wait' },
  cancelled: { title: '已取消', icon: CirclePause, tone: 'quiet' },
  uncertain: { title: '需核对微信', icon: CircleDashed, tone: 'alert' },
}
const route = (d: Decision) =>
  d.lane === 'direct'
    ? '@ 本人'
    : d.lane === 'passive'
      ? '被动回复'
      : d.lane === 'active'
        ? '主动接话'
        : '未记录路径'
const count = (d: Decision) => d.parts?.length || (d.message ? 1 : 0)
const fmt = (ms: number) => Number((ms / 1000).toFixed(3)) + ' 秒'
const clock = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai',
  hourCycle: 'h23',
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
})
const stamp = (s?: string) => (s && Number.isFinite(Date.parse(s)) ? clock.format(new Date(s)) : '—')
function action(d: Decision, simulation = false) {
  if (!simulation && d.delivery && Object.hasOwn(delivery, d.delivery)) return delivery[d.delivery]
  return d.decision === 'reply'
    ? { title: '建议回复', icon: Sparkles, tone: 'draft' }
    : { title: '跳过', icon: CirclePause, tone: 'quiet' }
}
type Feed = { chat: string; items?: Decision[]; error?: string }
export function useDecisions(chat: string, update?: string) {
  const queue = useMergeFeed(chat)
  const version = queue?.version ?? update
  const [data, setData] = useState<Feed>({ chat: '' })
  const [retry, attempt] = useState(0)
  useEffect(() => {
    if (!chat) return
    let live = true
    api<{ items: Decision[] }>('/v1/decisions?chat=' + encodeURIComponent(chat))
      .then(({ items }) => {
        if (live) setData({ chat, items: items.filter((d) => d.chat === chat).slice(0, 60) })
      })
      .catch(() => {
        if (live) setData({ chat, error: '暂时无法读取本群判定。' })
      })
    return () => {
      live = false
    }
  }, [chat, version, retry])
  return { queue, ...(data.chat === chat ? data : { chat }), retry: () => attempt((n) => n + 1) }
}
export type FeedState = ReturnType<typeof useDecisions>

function Originals({ decision: d }: { decision: Decision }) {
  const parts = d.parts?.length ? d.parts : d.message ? [d.message] : []
  if (!parts.length) return null
  return (
    <details className="as-original">
      <summary>查看原话 · {parts.length} 条</summary>
      {d.sender && <strong>{d.sender}</strong>}
      <ol>
        {parts.map((line, i) => (
          <li key={i}>{line}</li>
        ))}
      </ol>
    </details>
  )
}

export function SessionPath({
  decision: d,
  simulation = false,
  current = false,
}: {
  decision: Decision
  current?: boolean
  simulation?: boolean
}) {
  const n = count(d)
  const direct = d.lane === 'direct' || d.cooldown_kind === 'direct'
  const act = action(d, simulation)
  // A preflight warning can outlive the retry. Never present it as a final receipt.
  const retries = !simulation && direct && d.direct_retries ? d.direct_retries : 0
  const retryReason =
    !simulation && direct && ['cancelled', 'failed', 'pending'].includes(d.delivery || '')
      ? d.delivery_reason
      : undefined
  const cd = d.cooldown_kind && kinds[d.cooldown_kind]
  const remaining = typeof d.cooldown_remaining === 'number' && d.cooldown_remaining > 0
  const phase = d.session_state && states[d.session_state]
  const enriched = !!(
    phase ||
    cd ||
    n ||
    d.delivery ||
    d.task_goal ||
    d.semantic_candidate ||
    d.merge_reason ||
    d.atmosphere
  )
  if (!enriched && simulation) return null
  const steps = [
    {
      label: n > 1 ? '合并 ' + n + ' 条' : n === 1 ? '单条消息' : '收到消息',
      icon: n > 1 ? Layers3 : ArrowDownToLine,
      sub:
        typeof d.merge_wait_ms === 'number' && d.merge_wait_ms > 0
          ? (simulation ? '预计 ' : '等了 ') + fmt(d.merge_wait_ms)
          : n > 1
            ? '一起判断'
            : '输入',
    },
    {
      label: phase || (d.followup ? '连续追问' : '会话未记录'),
      icon: MessagesSquare,
      sub:
        d.addressee === 'other'
          ? '问其他人'
          : d.topic === 'new'
            ? '新话题'
            : d.topic === 'same'
              ? '原话题'
              : '会话',
    },
    {
      label: route(d),
      icon: direct ? AtSign : d.lane === 'passive' ? MessageCircleMore : UsersRound,
      sub: direct
        ? '优先回应'
        : d.help_request
          ? '公开求助'
          : d.source === 'image'
            ? '图文提问'
            : d.source === 'semantic'
              ? '语义判断'
              : '回复类型',
    },
    {
      label: direct ? '免冷却' : cd || '间隔未记录',
      icon: Timer,
      sub: direct
        ? '免接话限额'
        : typeof d.cooldown_seconds === 'number'
          ? '间隔 ' + d.cooldown_seconds + ' 秒'
          : '限频',
      tone: remaining || d.limited ? 'wait' : undefined,
    },
    {
      label: act.title,
      icon: act.icon,
      sub: simulation ? '模拟结果' : d.delivery ? '投递状态' : '未记录投递',
      tone: act.tone,
    },
  ]
  return (
    <div className="as-path" aria-label={simulation ? '模拟回复路径' : '本轮回复路径'} role="group">
      <ol className="as-flow">
        {steps.map(({ label, icon: Icon, sub, tone }, i) => (
          <li key={i} data-tone={tone}>
            <span>
              <Icon size={16} aria-hidden="true" />
            </span>
            <strong>{label}</strong>
            <small>{sub}</small>
          </li>
        ))}
      </ol>
      <GroupTurn decision={d} />
      <TurnAnalysis decision={d} simulation={simulation} />
      {(d.late_image ||
        retries ||
        retryReason ||
        d.greeting_fallback ||
        d.session_reason ||
        d.session_expires_at ||
        d.session_ttl ||
        d.limited ||
        remaining ||
        d.delivery === 'uncertain') && (
        <div className="as-why">
          <div className="al-session">
            {d.session_reason && <p>{d.session_reason}</p>}
            <SessionClock decision={d} current={current} simulation={simulation} />
          </div>
          {remaining ? (
            <p className="as-attention">判定时还需等待 {d.cooldown_remaining} 秒</p>
          ) : d.limited && !d.room_limited ? (
            <p className="as-attention">本轮触发频率限制</p>
          ) : null}
          {d.late_image && <p>已核对同一群友补发的图片，重新生成回复</p>}
          {retries > 0 && <p>投递前安排重试 {retries} 次</p>}
          {retryReason && <p className="as-attention">{retryReason}</p>}
          {d.greeting_fallback && <p className="as-attention">模型未及时回复，已用简短招呼</p>}
          {d.delivery === 'uncertain' && <p className="as-attention">请先查看原群回显，避免重复发送。</p>}
        </div>
      )}
    </div>
  )
}

// Simultaneous replies can have the same timestamp. Older servers lack seq.
const roundKey = (d: Decision) =>
  d.seq != null ? String(d.seq) : JSON.stringify([d.time, d.sender, d.message])

export function SessionPanel({
  decision,
  feed,
  describe,
  jump,
}: {
  decision?: string
  feed: FeedState
  describe: (row: Decision) => string
  jump: (id: 'au-rhythm' | 'au-scenarios' | 'au-people') => void
}) {
  const { chat, items, error, retry, queue } = feed
  const item = queue?.item
  const [pin, setPin] = useState<string | undefined>(decision)
  const timeline = useRef<HTMLOListElement>(null)
  const rounds = items?.slice(0, decision ? 60 : 12) ?? []
  const tracePending = decision && pin === decision
  const missing = tracePending && items && !items.some((d) => d.seq != null && String(d.seq) === decision)
  const navigated = useRef(false)
  useEffect(() => {
    if (!tracePending || !items || navigated.current || missing) return
    const el = timeline.current?.querySelector('button[aria-pressed="true"]')
    if (!el) return
    el.scrollIntoView({ block: 'nearest'})
    navigated.current = true
  }, [tracePending, items, missing])
  const index = pin
    ? Math.max(
        0,
        rounds.findIndex((d) => roundKey(d) === pin),
      )
    : 0
  const current = rounds[index]
  if (!chat) return null
  return (
    <section className="panel au-card as-panel" aria-label="本群会话">
      <div className="as-head">
        <h3>
          <MessagesSquare size={18} aria-hidden="true" />
          本群会话
        </h3>
        <div className="as-links">
          <button type="button" onClick={() => jump('au-people')}>
            <UsersRound size={14} />
            多人接话
          </button>
          <button type="button" onClick={() => jump('au-rhythm')}>
            <SlidersHorizontal size={14} />
            调整节奏
          </button>
          <button type="button" onClick={() => jump('au-scenarios')}>
            <Play size={14} />
            模拟场景
          </button>
        </div>
      </div>
      {queue?.failed && (
        <p className="as-empty" role="status">
          实时状态暂不可用，正在重连。下方仍可查看已记录的判定。
        </p>
      )}
      {item && (
        <LiveMerge key={[item.chat, item.parts, item.elapsed_ms, item.remaining_ms].join('|')} item={item} />
      )}
      {error ? (
        <div className="as-notice" role="alert">
          {error}
          <button type="button" onClick={retry}>
            <RefreshCw size={14} />
            重新读取
          </button>
        </div>
      ) : !items ? (
        <p className="as-empty">正在读取会话…</p>
      ) : missing ? (
        <div className="as-notice" role="status">
          近期判定中未找到第 {decision} 次决策。
          <button type="button" onClick={() => setPin(undefined)}>查看最新判定</button>
        </div>
      ) : !current ? (
        <p className="as-empty">本群还没有判定。收到新消息后，这里会展示接话路径。可先模拟不同场景。</p>
      ) : (
        <div className="as-board">
          <div className="as-timeline">
            <div className="as-caption">
              <span>最近轮次 · 最新在前</span>
              {index > 0 ? (
                <button
                  type="button"
                  onClick={() => {
                    setPin(undefined)
                    timeline.current?.scrollTo({ top: 0 })
                  }}
                >
                  回到最新
                </button>
              ) : (
                <span>北京时间</span>
              )}
            </div>
            <ol aria-label="最近轮次" ref={timeline}>
              {rounds.map((d, i) => {
                const a = action(d)
                const title = [d.sender, route(d), count(d) > 1 ? '合并 ' + count(d) + ' 条' : '', a.title]
                  .filter(Boolean)
                  .join(' · ')
                return (
                  <li key={d.seq ?? i}>
                    <button
                      type="button"
                      aria-pressed={index === i}
                      data-tone={a.tone}
                      aria-label={'查看第 ' + (i + 1) + ' 轮 · ' + stamp(d.time) + ' · ' + title}
                      onClick={() => setPin(i === 0 ? undefined : roundKey(d))}
                    >
                      <time dateTime={d.time}>{stamp(d.time)}</time>
                      <span className="as-marker" aria-hidden="true" />
                      <span className="as-line">
                        <strong>
                          {d.sender || (d.session_state && states[d.session_state]) || route(d)}
                        </strong>
                        {count(d) > 1 && <span>×{count(d)}</span>}
                      </span>
                      <span>{a.title}</span>
                    </button>
                  </li>
                )
              })}
            </ol>
            <TaskSummary decision={current} key={roundKey(current)} />
          </div>
          <div className="as-picked">
            <div className="as-caption">
              <span>
                {tracePending ? '第 ' + decision + ' 次决策' : index === 0 ? '最新判定' : '第 ' + (index + 1) + ' 轮'} ·{' '}
                {stamp(current.time) !== '—' ? timeLabel(current.time) : '时间未记录'}
              </span>
              <span>回复路径</span>
            </div>
            <SessionPath decision={current} current={index === 0} />
            <p className="as-reason">{describe(current)}</p>
            {!!current.hits?.length && (
              <details key={'score-' + roundKey(current)} className="as-original">
                <summary>本轮评分明细 · {current.hits.length} 项</summary>
                <ol>
                  {current.hits.map(({ name, score }, i) => (
                    <li key={i}>
                      {name} <strong>{score > 0 ? '+' : ''}{score} 分</strong>
                    </li>
                  ))}
                </ol>
              </details>
            )}
            <Originals decision={current} key={roundKey(current)} />
          </div>
        </div>
      )}
    </section>
  )
}
