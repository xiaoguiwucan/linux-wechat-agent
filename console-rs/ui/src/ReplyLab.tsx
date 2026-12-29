import { useEffect, useRef, useState } from 'react'
import {
  AlertCircle,
  AtSign,
  Bot,
  CalendarDays,
  Check,
  ChevronRight,
  Clipboard,
  FileText,
  History,
  MessageCircle,
  RefreshCw,
  Send,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  UsersRound,
} from 'lucide-react'
import { api, timeLabel, type Notify } from './api'
import './replylab.css'

type Chat = { username: string; display_name: string; is_group: boolean | number; message_count: number }
type Member = {
  member_username: string
  group_nickname?: string
  nickname?: string
  remark?: string
  alias?: string
  chat_username?: string
}
type Example = {
  message_uid: string
  chat_username: string
  display_content: string
  sender_hint: string
  is_outgoing: number
}
type Hit = { name: string; score?: number; effect?: string }
type Score = {
  score: number
  threshold: number
  mode_label?: string
  decision: string
  hits?: Hit[]
  suppressions?: Hit[]
}
type Preview = {
  chat: string
  text: string
  reply?: string
  scoring: Score
  message?: {
    message_uid?: string
    chat_username?: string
    reply_mention_required?: boolean
    reply_target_name?: string
  }
  memory?: Record<string, unknown[]>
  style_clone?: { applied?: boolean; style_card?: { display_name?: string } }
}
type Row = {
  outbox_id: string
  created_at: string
  chat_display_name: string
  chat_username: string
  source_text: string
  reply_text: string
  mode: string
  status: string
  error?: string
  attempt_count?: number
  sent_confirmed?: number
  score: number
  threshold: number
  decision?: string
  details?: {
    stage?: string
    error?: string
    mention?: Member
    mention_required?: boolean
    confirmation?: { ok?: boolean }
    delays?: { send_delay_seconds?: number }
  }
}
type Action = {
  source: Chat
  target: Chat
  send: boolean
  body: string
  reportDay?: string
  mention?: Member
  preview?: Preview
}
const tabs = [
  { label: '评分与回复', icon: MessageCircle },
  { label: '群聊日报', icon: CalendarDays },
  { label: '发件记录', icon: History },
]
const modes = { quiet: '安静', normal: '正常', active: '活跃', wild: '发疯' }
const dayInShanghai = (offset = 0) =>
  new Intl.DateTimeFormat('sv-SE', { timeZone: 'Asia/Shanghai' }).format(Date.now() - offset * 86400000)
const memberName = (m: Member) => (m.group_nickname || m.nickname || m.remark || m.alias || '').trim()
const group = (c: Chat) =>
  !!c.username && !!c.display_name?.trim() && (!!c.is_group || c.username.endsWith('@chatroom'))
const errorText = (e: unknown) =>
  e instanceof Error && e.message && e.message !== '[object Object]'
    ? e.message
    : '请求失败，请查看运行日志。'
const loadChats = async () => (await api<{ chats: Chat[] }>('/api/chats')).chats || []
const loadMembers = async (id: string) => {
  const data = await api<{ members: Member[] }>(
    '/api/chat-members?chat=' + encodeURIComponent(id) + '&limit=1000',
  )
  return (data.members || []).filter(
    (m) => m.member_username && memberName(m) && (!m.chat_username || m.chat_username === id),
  )
}
const unique = (rows: Chat[], chat: Chat) => {
  const matches = rows.filter((c) => c.display_name?.trim() === chat.display_name.trim())
  return matches.length === 1 && matches[0].username === chat.username && group(matches[0])
}
const uniqueMember = (rows: Member[], m: Member) =>
  !['所有人', '全体', '全体成员'].includes(memberName(m)) &&
  rows.filter((r) => memberName(r) === memberName(m)).length === 1 &&
  rows.some(
    (r) => r.member_username === m.member_username && memberName(r) === memberName(m) && r.alias === m.alias,
  )
const warning = (message: string) =>
  message && (
    <p className="lab-warning" role="alert">
      <AlertCircle size={15} />
      {message}
    </p>
  )

function GroupSelect({
  label,
  items,
  value,
  onChange,
}: {
  label: string
  items: Chat[]
  value: string
  onChange: (id: string) => void
}) {
  return (
    <label>
      {label}
      <select aria-label={label} className="input" value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="">请选择已同步的群聊</option>
        {items.map((item) => (
          <option key={item.username} value={item.username}>
            {item.display_name} · {item.username}
          </option>
        ))}
      </select>
    </label>
  )
}

function ScoreCard({ result }: { result?: Preview }) {
  const score = result?.scoring
  const reasons = [...(score?.hits || []), ...(score?.suppressions || [])]
  return (
    <section className="panel lab-card">
      <h3>
        <SlidersHorizontal size={17} />
        评分明细
      </h3>
      {score ? (
        <>
          <div className="lab-score">
            <strong>
              {score.score ?? '—'}
              <small> / {score.threshold ?? '—'}</small>
            </strong>
            <div>
              <b>
                {score.decision === 'reply'
                  ? '建议接话'
                  : score.decision === 'ignore'
                    ? '忽略消息'
                    : '建议沉默'}
              </b>
              <small>{score.mode_label} · 得分 / 门槛</small>
            </div>
          </div>
          {reasons.map((hit, i) => (
            <div className="lab-row" key={i}>
              <span>{hit.name}</span>
              <b>
                {hit.score != null
                  ? (hit.score > 0 ? '+' : '') + hit.score
                  : hit.effect === 'ignore'
                    ? '忽略'
                    : '抑制'}
              </b>
            </div>
          ))}
          {!reasons.length && <p>没有命中评分项。</p>}
          {result?.memory && (
            <p>
              引用了 {result.memory.summaries?.length || 0} 条摘要、{result.memory.facts?.length || 0}{' '}
              条事实和 {result.memory.vector_memories?.length || 0} 条历史片段。
            </p>
          )}
          {result?.style_clone?.applied && (
            <p>已按 {result.style_clone.style_card?.display_name || '群内人格'} 的风格改写。</p>
          )}
        </>
      ) : (
        <p>
          先选择群聊，输入一条消息，再查看命中项和抑制原因。这里按所选模式调试，单群策略请到
          <a href="#automation">自动接话</a>模拟。
        </p>
      )}
    </section>
  )
}

function status(row: Row) {
  if (row.error || row.status === 'failed') return '操作失败'
  if (row.status === 'drafted' || (row.status === 'sent' && row.mode === 'draft_only')) return '已粘贴草稿'
  if (row.sent_confirmed || row.details?.confirmation?.ok) return '已确认发送'
  if (row.status === 'sent') return '已提交，待核对'
  if (row.status === 'submitting') return '正在提交'
  if (row.status === 'approved') return '已审核'
  return '待处理'
}

function Outbox({
  rows,
  loading,
  refresh,
  error,
  full,
}: {
  rows: Row[]
  loading: boolean
  refresh: () => void
  error: string
  full: boolean
}) {
  const [q, setQ] = useState('')
  const [failed, setFailed] = useState(false)
  const filtered = full
    ? rows.filter(
        (r) =>
          (!failed || !!r.error || r.status === 'failed') &&
          [r.chat_display_name, r.reply_text, r.source_text, r.error, r.outbox_id]
            .join(' ')
            .toLowerCase()
            .includes(q.trim().toLowerCase()),
      )
    : rows.slice(0, 4)
  return (
    <section className="panel lab-card lab-outbox">
      <div className="lab-head">
        <h3>
          <History size={17} />
          {full ? '发件记录' : '最近操作'}
        </h3>
        <button type="button" aria-label="刷新发件记录" onClick={refresh} disabled={loading}>
          <RefreshCw size={16} />
        </button>
      </div>
      {full && (
        <>
          <p>查看最近 100 条发件记录。待核对的消息请先查看微信回显，避免重复提交。</p>
          <div className="lab-filter">
            <input
              type="search"
              className="input"
              placeholder="搜索群名、内容、失败原因或编号"
              aria-label="搜索发件记录"
              value={q}
              onChange={(e) => setQ(e.target.value)}
            />
            <label>
              <input type="checkbox" checked={failed} onChange={(e) => setFailed(e.target.checked)} />
              仅看失败
            </label>
          </div>
        </>
      )}
      {warning(error)}
      {!filtered.length && !error && <p>{loading ? '正在读取记录…' : '暂无符合条件的记录'}</p>}
      {filtered.map((row) => (
        <details key={row.outbox_id}>
          <summary>
            <b>{row.chat_display_name || row.chat_username}</b>
            <span data-failed={!!row.error || row.status === 'failed'}>{status(row)}</span>
            <ChevronRight size={14} />
            <small>
              {timeLabel(row.created_at)} ·{' '}
              {row.mode === 'draft_only' ? '草稿' : row.mode === 'auto_send' ? '自动发送' : '人工发送'}
            </small>
          </summary>
          {(row.error || row.details?.error) && (
            <p className="lab-issue">失败原因 · {row.error || row.details?.error}</p>
          )}
          {row.details?.stage && <p>处理阶段 · {row.details.stage}</p>}
          {row.source_text && <p>原消息 · {row.source_text}</p>}
          {row.details?.mention_required && row.details.mention && (
            <p className="lab-at">原生 @ · {memberName(row.details.mention)}</p>
          )}
          <div className="lab-copy">{row.reply_text || '没有文字内容'}</div>
          <small>记录编号 · {row.outbox_id}</small>
          {row.decision && (
            <small>
              得分 {row.score} / 门槛 {row.threshold}
            </small>
          )}
        </details>
      ))}
    </section>
  )
}

function Review({ action, cancel, submit }: { action: Action; cancel: () => void; submit: () => void }) {
  const ref = useRef<HTMLDialogElement>(null)
  const [name, setName] = useState('')
  useEffect(() => {
    ref.current?.showModal()
  }, [])
  const { target, source, send, mention, reportDay } = action
  return (
    <dialog ref={ref} className="lab-review" aria-labelledby="lab-review-title" onCancel={cancel}>
      <h3 id="lab-review-title">
        <ShieldCheck size={18} />
        {send ? '核对微信发送内容' : '核对微信草稿'}
      </h3>
      <p>目标群</p>
      <b>{target.display_name}</b>
      <small>{target.username}</small>
      {reportDay && (
        <>
          <p>日报来源 · {source.display_name}</p>
          <small>{source.username}</small>
        </>
      )}
      {source.username !== target.username && (
        <p className="lab-issue">日报会把来源群的聊天信息带到另一个群，请核对分享范围。</p>
      )}
      <div className="lab-copy">
        {mention && (
          <div className="lab-at">
            原生 @{memberName(mention)} · {mention.member_username}
          </div>
        )}
        {action.body}
      </div>
      <p>
        {reportDay ? '日报图片将在确认后生成。' : ''}
        {send ? '工作台会切换到目标群并直接发送。' : '工作台会切换到目标群并写入微信输入框，不会按下发送。'}
      </p>
      {send && (
        <label>
          输入完整目标群名确认
          <input
            className="input"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
        </label>
      )}
      <div className="lab-actions">
        <button className="btn" type="button" onClick={cancel}>
          返回修改
        </button>
        <button
          className={'btn ' + (send ? 'lab-send' : 'primary')}
          type="button"
          disabled={send && name !== target.display_name}
          onClick={submit}
        >
          {send ? '确认发送到微信' : '确认粘贴草稿'}
        </button>
      </div>
    </dialog>
  )
}

type DeliveryProps = { notify: Notify; refresh: () => void; setBusy: (v: boolean) => void }

function Delivery({
  request,
  blocked,
  notify,
  refresh,
  setBusy,
}: DeliveryProps & { request: Omit<Action, 'send'>; blocked: string }) {
  const [review, setReview] = useState<Action>()
  const [result, setResult] = useState<{ text: string; bad: boolean }>()
  const lock = useRef(false)
  const report = !!request.reportDay
  async function submit() {
    if (lock.current || !review || blocked || result) return
    const { source, target, send, reportDay, body, mention, preview } = review
    lock.current = true
    setReview(undefined)
    setBusy(true)
    let started = false
    try {
      const chats = await loadChats()
      if (!unique(chats, source) || !unique(chats, target))
        throw new Error('群名变化、重名或同步记录已失效，请重新选择群聊。')
      if (mention && !uniqueMember(await loadMembers(target.username), mention))
        throw new Error('成员名片已变化或存在重名，请重新选择成员。')
      if (
        preview &&
        (preview.chat !== target.username ||
          (preview.message?.chat_username && preview.message.chat_username !== target.username))
      )
        throw new Error('预览群聊与目标群不一致，请重新生成。')
      // The report route supports both paste and send. Neither is a read-only preview.
      // Pass only the exact database IDs to avoid fuzzy name resolution.
      const payload = reportDay
        ? {
            source_chat_username: source.username,
            source_chat_display_name: source.display_name,
            target_chat_username: target.username,
            target_chat_display_name: target.display_name,
            day: reportDay,
            send,
            confirm_action: true,
          }
        : {
            chat: target.username,
            chat_display_name: target.display_name,
            message_uid: preview?.message?.message_uid || '',
            source_text: preview?.text || '',
            reply_text: body,
            scoring: preview?.scoring || {},
            confirm_action: true,
            ...(mention
              ? {
                  mention_target: memberName(mention),
                  mention: {
                    member_username: mention.member_username,
                    group_nickname: memberName(mention),
                    alias: mention.alias || '',
                  },
                  details: { mention_required: true },
                }
              : {}),
          }
      started = true
      const data = await api<{ sent?: boolean; uncertain?: boolean; confirmed?: boolean; outbox?: Row }>(
        reportDay ? '/api/reports/group-daily' : send ? '/api/reply/send' : '/api/reply/draft',
        payload,
      )
      if (data.uncertain || data.sent !== send) throw new Error('微信操作结果尚未确认。')
      const description = send
        ? data.confirmed || data.outbox?.sent_confirmed
          ? '发送已确认'
          : '已提交，请在微信核对回显'
        : '已粘贴到微信输入框，尚未发送'
      const text = target.display_name + ' · ' + description
      setResult({ text, bad: false })
      notify(text)
    } catch (e) {
      const text = errorText(e) + (started ? ' 请先核对微信和发件记录，避免重复操作。' : '')
      setResult({ text, bad: true })
      notify(text, true)
    } finally {
      setBusy(false)
      lock.current = false
      if (started) refresh()
    }
  }
  return (
    <>
      {warning(blocked)}
      {result ? (
        <>
          {result.bad ? (
            warning(result.text)
          ) : (
            <p className="lab-ok" role="status">
              <Check size={16} />
              {result.text}
            </p>
          )}
          <button type="button" className="btn" onClick={() => setResult(undefined)}>
            已核对微信，重新操作
          </button>
        </>
      ) : (
        <div className="lab-actions">
          <button
            type="button"
            className="btn"
            disabled={!!blocked}
            onClick={() => setReview({ ...request, send: false })}
          >
            <Clipboard size={15} />
            {report ? '粘贴日报到微信（不发送）' : '粘贴到微信（不发送）'}
          </button>
          <button
            type="button"
            className="btn lab-send"
            disabled={!!blocked}
            onClick={() => setReview({ ...request, send: true })}
          >
            <Send size={15} />
            {report ? '发送日报' : '发送到微信'}
          </button>
        </div>
      )}
      {review && <Review action={review} cancel={() => setReview(undefined)} submit={submit} />}
    </>
  )
}

function ReplyComposer({
  chat,
  chats,
  delivery,
  defaultMode,
}: {
  chat: Chat
  chats: Chat[]
  delivery: DeliveryProps
  defaultMode: string
}) {
  const [text, setText] = useState('')
  const [uid, setUid] = useState('')
  const [mode, setMode] = useState(defaultMode)
  const [examples, setExamples] = useState<Example[]>()
  const [result, setResult] = useState<Preview>()
  const [body, setBody] = useState('')
  const [pending, setPending] = useState('')
  const [error, setError] = useState('')
  const [members, setMembers] = useState<Member[]>([])
  const [useMention, setUseMention] = useState(false)
  const [memberId, setMemberId] = useState('')
  const member = useMention ? members.find((m) => m.member_username === memberId) : undefined
  function invalidate() {
    setError('')
    setResult(undefined)
    setBody('')
    setUseMention(false)
    setMemberId('')
  }
  async function populate(key: 'messages' | 'members') {
    if (pending) return
    setPending(key)
    setError('')
    try {
      if (key === 'messages') {
        const data = await api<{ messages: Example[] }>(
          '/api/chats/messages?chat=' + encodeURIComponent(chat.username) + '&type=text&limit=24',
        )
        setExamples(
          (data.messages || []).filter(
            (row) => row.chat_username === chat.username && row.display_content && !row.is_outgoing,
          ),
        )
      } else {
        setMembers(await loadMembers(chat.username))
        setMemberId('')
      }
    } catch (e) {
      setError(errorText(e))
    } finally {
      setPending('')
    }
  }
  async function evaluate(generate: boolean) {
    if (!text.trim() || pending) return
    invalidate()
    setPending(generate ? 'preview' : 'score')
    try {
      const preview = await api<Preview>(generate ? '/api/preview-reply' : '/api/debug-talk', {
        chat: chat.username,
        text: text.trim(),
        message_uid: uid,
        mode,
        recent_limit: 18,
        context: { group_auto_reply_enabled: true },
      })
      if (
        preview.chat !== chat.username ||
        (preview.message?.chat_username && preview.message.chat_username !== chat.username)
      )
        throw new Error('未能核对消息所属群，请重新选择。')
      if (generate && !preview.reply?.trim()) throw new Error('模型未返回可用回复，请检查模型配置。')
      setResult(preview)
      setBody(preview.reply?.trim() || '')
      if (generate && preview.message?.reply_mention_required) {
        setUseMention(true)
        setMembers(await loadMembers(chat.username))
      }
    } catch (e) {
      setError(errorText(e))
    } finally {
      setPending('')
    }
  }
  const blocked = !unique(chats, chat)
    ? '目标群重名或不可用，请先核对会话。'
    : !body.trim()
      ? '请填写回复正文。'
      : /[@＠](?:所有人|全体)/.test(body)
        ? '不能提及全体成员。'
        : /^[@＠]/.test(body.trim())
          ? '请移除正文开头的文字 @，使用下方的原生蓝色 @ 选择成员。'
          : useMention && !member
            ? '请选择要提及的群成员。'
            : member && !uniqueMember(members, member)
              ? '群内存在同名成员或名片无效，无法准确核对。'
              : ''
  return (
    <>
      <section className="panel lab-card">
        <div className="lab-head">
          <h3>
            <MessageCircle size={17} />
            接话调试
          </h3>
          <small>只分析，不操作微信</small>
        </div>
        <fieldset disabled={!!pending}>
          <label>
            调试模式
            <select
              className="input"
              aria-label="调试模式"
              value={mode}
              onChange={(e) => {
                setMode(e.target.value)
                invalidate()
              }}
            >
              {Object.entries(modes).map(([id, name]) => (
                <option key={id} value={id}>
                  {name}
                </option>
              ))}
            </select>
          </label>
          <div className="lab-head">
            <label htmlFor="lab-text">待判断的消息</label>
            <button type="button" onClick={() => populate('messages')}>
              <History size={14} />
              读取近期文字
            </button>
          </div>
          {examples &&
            (examples.length ? (
              <select
                className="input"
                aria-label="最近消息"
                value={uid}
                onChange={(e) => {
                  const row = examples.find((r) => r.message_uid === e.target.value)
                  setUid(row?.message_uid || '')
                  setText(row?.display_content || '')
                  invalidate()
                }}
              >
                <option value="">手动填写或选择近期消息</option>
                {examples.map((r) => (
                  <option key={r.message_uid} value={r.message_uid}>
                    {r.sender_hint} · {r.display_content.slice(0, 65)}
                  </option>
                ))}
              </select>
            ) : (
              <small>没有可用的近期文字消息</small>
            ))}
          <textarea
            id="lab-text"
            className="input"
            rows={4}
            maxLength={2000}
            value={text}
            placeholder="输入群友的一条消息，看看助手会不会回应。"
            onChange={(e) => {
              setText(e.target.value)
              setUid('')
              invalidate()
            }}
          />
          <small>生成预览会将问题、必要的群聊上下文和记忆交给当前模型。</small>
          <div className="lab-actions">
            <button type="button" className="btn" disabled={!text.trim()} onClick={() => evaluate(false)}>
              <SlidersHorizontal size={15} />
              {pending === 'score' ? '评分中…' : '评分调试'}
            </button>
            <button
              type="button"
              className="btn primary"
              disabled={!text.trim()}
              onClick={() => evaluate(true)}
            >
              <Sparkles size={15} />
              {pending === 'preview' ? '生成中…' : '生成回复预览'}
            </button>
          </div>
        </fieldset>
        {warning(error)}
      </section>
      <ScoreCard result={result} />
      {result?.reply && (
        <section className="panel lab-card">
          <div className="lab-head">
            <h3>
              <Bot size={17} />
              回复预览
            </h3>
            <small>可编辑</small>
          </div>
          <fieldset disabled={!!pending}>
            <textarea
              className="input"
              aria-label="回复正文"
              rows={5}
              value={body}
              onChange={(e) => setBody(e.target.value)}
            />
            <label className="lab-check">
              <input
                type="checkbox"
                checked={useMention}
                onChange={(e) => {
                  setUseMention(e.target.checked)
                  setMemberId('')
                  if (e.target.checked) void populate('members')
                }}
              />
              <AtSign size={16} />
              原生蓝色 @
            </label>
            {useMention && (
              <>
                <div className="lab-head">
                  <label htmlFor="lab-member">要提及的成员</label>
                  <button type="button" onClick={() => populate('members')}>
                    刷新成员
                  </button>
                </div>
                <select
                  id="lab-member"
                  className="input"
                  value={memberId}
                  onChange={(e) => setMemberId(e.target.value)}
                >
                  <option value="">
                    {pending === 'members'
                      ? '正在读取成员…'
                      : members.length
                        ? '选择成员并核对群名片'
                        : '未找到可用的群成员'}
                  </option>
                  {members.map((m) => (
                    <option key={m.member_username} value={m.member_username}>
                      {memberName(m)} · {m.member_username}
                    </option>
                  ))}
                </select>
                <small>在微信中核对原生提及，核对失败会停止操作。不要在正文开头重复输入 @。</small>
              </>
            )}
            {result.scoring?.decision !== 'reply' && (
              <p className="lab-issue">本次评分建议保持沉默，请再次核对是否需要回复。</p>
            )}
            <Delivery
              {...delivery}
              request={{ source: chat, target: chat, body: body.trim(), mention: member, preview: result }}
              blocked={blocked}
            />
          </fieldset>
        </section>
      )}
    </>
  )
}

function DailyReport({ source, chats, delivery }: { source: Chat; chats: Chat[]; delivery: DeliveryProps }) {
  const [day, setDay] = useState(() => dayInShanghai())
  const [targetId, setTarget] = useState(source.username)
  const target = chats.find((c) => c.username === targetId)
  const body = day + '（北京时间）群聊日报图片 · 来源「' + source.display_name + '」'
  const blocked =
    !day || day > dayInShanghai()
      ? '请选择今天或更早的日期。'
      : !target || !unique(chats, source) || !unique(chats, target)
        ? '来源群或目标群重名或不可用，请先核对会话。'
        : ''
  return (
    <section className="panel lab-card">
      <h3>
        <CalendarDays size={17} />
        日报范围
      </h3>
      <p>根据已同步的群记录生成一张日报图片。模型可能读取当天的群内消息，生成后将直接执行你确认的操作。</p>
      <div className="lab-date">
        <label>
          统计日期
          <input
            type="date"
            className="input"
            value={day}
            max={dayInShanghai()}
            onChange={(e) => setDay(e.target.value)}
          />
        </label>
        <button type="button" className="btn" onClick={() => setDay(dayInShanghai(1))}>
          昨天
        </button>
        <button type="button" className="btn" onClick={() => setDay(dayInShanghai())}>
          今天
        </button>
      </div>
      <GroupSelect label="接收群" value={targetId} items={chats.filter(group)} onChange={setTarget} />
      <div className="lab-copy">
        <FileText size={17} /> {body}
      </div>
      {target && (
        <>
          {source.username !== target.username && (
            <p className="lab-issue">接收群与来源群不同，请确认可以分享本群信息。</p>
          )}
          <p>粘贴会切到微信并写入图片，发送会重新生成图片并直接提交。若已经粘贴，请先手动检查微信草稿。</p>
          <Delivery
            key={day + target.username}
            {...delivery}
            blocked={blocked}
            request={{ source, target, reportDay: day, body }}
          />
        </>
      )}
    </section>
  )
}

export function ReplyLab({ notify }: { notify: Notify }) {
  const [tab, setTab] = useState(0)
  const [chats, setChats] = useState<Chat[]>([])
  const [id, setId] = useState('')
  const [refreshKey, bump] = useState(0)
  const [mode, setMode] = useState('normal')
  const [error, setError] = useState('')
  const [loading, setLoading] = useState(true)
  const [busy, setBusy] = useState(false)
  const [outbox, setOutbox] = useState<Row[]>([])
  const [outboxError, setOutboxError] = useState('')
  const [reading, setReading] = useState(false)
  const [count, setCount] = useState(0)
  const refresh = () => setCount((n) => n + 1)
  useEffect(() => {
    let active = true
    setReading(true)
    api<{ outbox: Row[] }>('/api/reply/outbox?limit=100')
      .then((data) => {
        if (active) {
          setOutbox(data.outbox || [])
          setOutboxError('')
        }
      })
      .catch((e) => {
        if (active) setOutboxError(errorText(e))
      })
      .finally(() => {
        if (active) setReading(false)
      })
    return () => {
      active = false
    }
  }, [count])
  useEffect(() => {
    let active = true
    setLoading(true)
    setError('')
    Promise.all([loadChats(), api('/api/status-lite').catch(() => null)])
      .then(([rows, state]) => {
        if (!active) return
        setChats(rows)
        const current = state?.config?.agent?.reply_mode
        if (Object.hasOwn(modes, current)) setMode(current)
      })
      .catch((e) => {
        if (active) {
          setChats([])
          setError(errorText(e))
        }
      })
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [refreshKey])
  const groups = chats.filter(group)
  const chat = groups.find((c) => c.username === id)
  const history = (
    <Outbox rows={outbox} error={outboxError} loading={reading} refresh={refresh} full={tab === 2} />
  )
  const delivery = { notify, refresh, setBusy }
  return (
    <div className="lab-root">
      <div role="group" className="lab-tabs panel" aria-label="测试工具">
        {tabs.map(({ label, icon: Icon }, i) => (
          <button
            type="button"
            key={label}
            aria-pressed={i === tab}
            disabled={busy}
            onClick={() => {
              setTab(i)
              if (i === 2) refresh()
            }}
          >
            <Icon size={16} />
            {label}
          </button>
        ))}
      </div>
      {tab === 2 ? (
        history
      ) : (
        <div className="lab-grid">
          <fieldset className="lab-main" disabled={busy}>
            <section className="panel lab-card">
              <div className="lab-head">
                <h3>
                  <UsersRound size={17} />
                  {tab === 0 ? '测试群聊' : '日报来源'}
                </h3>
                <button
                  type="button"
                  disabled={loading}
                  onClick={() => {
                    setId('')
                    bump((k) => k + 1)
                  }}
                >
                  <RefreshCw size={14} />
                  刷新群聊
                </button>
              </div>
              {loading ? (
                <p>正在读取同步群聊…</p>
              ) : groups.length ? (
                <GroupSelect
                  label={tab === 0 ? '选择群聊' : '来源群'}
                  items={groups}
                  value={id}
                  onChange={setId}
                />
              ) : (
                <p>
                  没有可用的同步群聊。可前往<a href="#automation">自动接话</a>选择当前群，模拟短句判定。
                </p>
              )}
              {warning(error)}
              {chat && (
                <small>
                  已同步 {Number(chat.message_count || 0).toLocaleString('zh-CN')} 条消息 · {chat.username}
                </small>
              )}
            </section>
            {chat &&
              (tab === 0 ? (
                <ReplyComposer
                  key={chat.username}
                  chat={chat}
                  chats={chats}
                  delivery={delivery}
                  defaultMode={mode}
                />
              ) : (
                <DailyReport key={chat.username} source={chat} chats={chats} delivery={delivery} />
              ))}
          </fieldset>
          <div className="lab-side">
            <section className="panel lab-card">
              <h3>
                <ShieldCheck size={17} />
                操作说明
              </h3>
              <p>
                {tab === 0
                  ? '评分调试和生成回复预览都不会修改微信。可以在发送前调整回复并选择需要原生 @ 的群成员。'
                  : '这里只核对日报日期和群聊范围。确认粘贴或发送后才会生成图片并操作微信。'}
              </p>
              <p>确认前请检查群名、正文和微信草稿。切换群聊后需要重新核对。</p>
              <a href="#automation">
                单群策略与接话模拟
                <ChevronRight size={14} />
              </a>
            </section>
            {history}
          </div>
        </div>
      )}
      {busy && (
        <div className="lab-pending" role="status">
          正在处理已确认的微信操作，请稍候…
        </div>
      )}
    </div>
  )
}
