import { useEffect, useRef, useState } from 'react'
import {
  Activity,
  ArrowUpRight,
  Bot,
  Check,
  CircleAlert,
  Clock3,
  Copy,
  FilePenLine,
  FileText,
  LoaderCircle,
  OctagonPause,
  Power,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  UsersRound,
  Zap,
} from 'lucide-react'
import { api, timeLabel } from './api'
import type { Live, Notify } from './api'
import './automation.css'

type Rule = {
  strategy: 'persona' | 'simple'
  mode: 'off' | 'draft' | 'auto'
  chat: string
  self_name?: string
  trigger: string
  instruction: string
  cooldown: number
}
type Policy = {
  mode: string
  mode_label: string
  threshold: number
  agent_name: string
  personality: string
  aliases: string[]
  auto_reply_enabled: boolean
  agent_enabled: boolean
  sender_enabled: boolean
  paused: boolean
  style_enabled: boolean
  send_delay_min_seconds: number
  send_delay_max_seconds: number
  poll_interval_seconds: number
  min_interval_seconds: number
  hourly_limit: number
  streak_limit: number
  allowed: boolean
  configured: boolean
  enabled?: boolean
  use_global?: boolean
}
type Decision = Pick<Policy, 'threshold' | 'mode_label'> & {
  chat: string
  time: string
  score: number | null
  reason: string
  decision: string
  hits: { name: string; score: number }[]
}
type Draft = { id: number; kind: string; chat: string; text: string; time: string }
type Props = { live: Live | null; overview: any; onChange: () => void; notify: Notify }

const modes = [
  { id: 'off', label: '关闭', icon: Power, hint: '不监听消息。保存后保留配置，方便下次开启。' },
  {
    id: 'draft',
    label: '仅生成草稿',
    icon: FilePenLine,
    hint: '模型生成的回复只保存在工作台，不会写入微信或发送。',
  },
  {
    id: 'auto',
    label: '自动发送',
    icon: Zap,
    hint: '匹配的消息会触发模型回复并直接发到目标群，开启前需再次核对群名。',
  },
] as const
// Rules saved before the strategy selector always used the simple trigger.
const initial: Rule = {
  strategy: 'simple',
  mode: 'off',
  chat: '',
  self_name: '',
  trigger: '小助手',
  instruction: '',
  cooldown: 120,
}
const validTrigger = (text: string) => {
  const length = Array.from(text).length
  return length >= 2 && length <= 32 && text.trim() === text
}
function selfNameError(name = '') {
  if (Array.from(name).length > 64) return '群昵称最多 64 个字。'
  if (/[@＠\p{Cc}\p{Zl}\p{Zp}]/u.test(name) || name.trim() !== name)
    return '群昵称不能包含 @、换行或首尾空格。'
  if (name === '所有人' || name === '全体成员')
    return '请输入自己的群昵称，不能使用「所有人」或「全体成员」。'
  return ''
}
const same = (a: Rule, b: Rule) => (Object.keys(initial) as (keyof Rule)[]).every((k) => a[k] === b[k])
const err = (e: unknown) => (e instanceof Error ? e.message : '请求失败，请重新核对状态')

function checkGroup(live: Live | null) {
  if (!live) return '等待微信桌面连接'
  if (!live.logged_in) return '请先登录微信'
  if (!live.group || !live.active) return '请先在微信中打开目标群'
  const matches = live.sessions.filter((s) => s.name === live.active)
  if (matches.length !== 1 || matches[0].duplicate || !matches[0].selected || !live.verified)
    return '无法唯一确认当前群，请核对群标题与选中会话'
  if (live.searching || live.popup) return '请先退出微信搜索或关闭弹窗'
  if (!live.focused || !live.editable) return '请选择微信聊天窗口并检查消息输入框'
  if (live.draft) return '微信已有草稿，请先手动处理'
  return ''
}

function usePolicy(chat: string, overview: unknown) {
  const [state, setState] = useState<{ chat: string; policy?: Policy; error?: string }>({ chat: '' })
  useEffect(() => {
    if (!chat) {
      setState({ chat: '' })
      return
    }
    let active = true
    api<Policy>('/v1/policy?chat=' + encodeURIComponent(chat))
      .then((policy) => {
        if (active) setState({ chat, policy })
      })
      .catch((error) => {
        if (active) setState({ chat, error: err(error) })
      })
    return () => {
      active = false
    }
  }, [chat, overview])
  return state.chat === chat ? state : { chat }
}

function policyBlock(policy: Policy) {
  if (policy.sender_enabled) return '请先在「接话策略」中关闭经典自动发送器。'
  if (!policy.agent_enabled) return 'Agent 分析已关闭，请在「人格设置」中开启。'
  if (policy.paused !== false) return '接话已暂停，请先在「接话策略」中核对维修暂停状态。'
  if (!policy.allowed) return '此群不在允许范围内或缺少群标识，请在「接话策略」中核对目标群。'
  return ''
}
const acceptsOrdinary = (policy: Policy) => policy.auto_reply_enabled && policy.enabled !== false

function PolicyDetails({
  policy,
  chat,
  error,
  refresh,
}: {
  policy?: Policy
  chat: string
  error?: string
  refresh: () => void
}) {
  return (
    <section className="au-policy" aria-label="目标群策略">
      {!chat ? (
        <p className="au-mode-hint">选择目标群后，查看这个群使用的人格、评分门槛和回复频率。</p>
      ) : error ? (
        <p className="au-warning" role="alert">
          {error}
          <button type="button" onClick={refresh}>
            重试
          </button>
        </p>
      ) : !policy ? (
        <p className="au-mode-hint" role="status">
          正在读取目标群策略…
        </p>
      ) : (
        <>
          <div className="au-persona">
            <div className="au-head">
              <h3>
                <Bot size={18} />
                {policy.agent_name || '群聊助手'}
              </h3>
              <small>{policy.configured && !policy.use_global ? '单群评分策略' : '沿用全局评分'}</small>
            </div>
            <p>{policy.personality || '未填写人格提示词'}</p>
            <small>别名 · {policy.aliases?.join('、') || '未设置'}</small>
            <small>性格改写 · {policy.style_enabled ? '已开启' : '已关闭'}</small>
          </div>
          <dl className="au-facts">
            <div>
              <dt>评分门槛</dt>
              <dd>
                {policy.mode_label || policy.mode} · {policy.threshold} 分
              </dd>
            </div>
            <div>
              <dt>回复范围</dt>
              <dd>{acceptsOrdinary(policy) ? '提及或评分达标' : '仅被提及时'}</dd>
            </div>
            <div>
              <dt>轮询间隔</dt>
              <dd>{policy.poll_interval_seconds} 秒</dd>
            </div>
            <div>
              <dt>自动发送延时</dt>
              <dd>
                {policy.send_delay_min_seconds === policy.send_delay_max_seconds
                  ? policy.send_delay_min_seconds
                  : policy.send_delay_min_seconds + '–' + policy.send_delay_max_seconds}{' '}
                秒
              </dd>
            </div>
            {policy.min_interval_seconds > 0 && (
              <div>
                <dt>最小回复间隔</dt>
                <dd>{policy.min_interval_seconds} 秒</dd>
              </div>
            )}
            {policy.hourly_limit > 0 && (
              <div>
                <dt>每小时上限</dt>
                <dd>{policy.hourly_limit} 次</dd>
              </div>
            )}
            {policy.streak_limit > 0 && (
              <div>
                <dt>连续回复上限</dt>
                <dd>{policy.streak_limit} 次</dd>
              </div>
            )}
          </dl>
          {policyBlock(policy) && (
            <p className="au-warning" role="alert">
              <CircleAlert size={15} />
              {policyBlock(policy)}
            </p>
          )}
        </>
      )}
      <div className="au-policy-links">
        <a href="/classic#persona" target="_blank" rel="noopener">
          人格设置
          <ArrowUpRight size={14} />
        </a>
        <a href="/classic#talk" target="_blank" rel="noopener">
          接话策略
          <ArrowUpRight size={14} />
        </a>
      </div>
      <small>在经典控制台修改设置后，工作台会重新读取。请保持经典自动发送器关闭。</small>
    </section>
  )
}

const reasons: Record<string, string> = {
  score_below_threshold: '评分未达门槛',
  below_threshold: '评分未达门槛',
  threshold_met: '评分达到门槛',
  mentioned: '消息提到了机器人',
  mentions_only: '只在被提及时接话',
  excluded_member: '已排除此成员',
  min_interval: '未达到最小回复间隔',
  hourly_limit: '已达到每小时上限',
  streak_limit: '已达到连续回复上限',
}
function LastDecision({ decision, chat }: { decision?: Decision; chat: string }) {
  const relevant = decision?.chat === chat && !!chat
  const reply = decision?.decision === 'reply'
  return (
    <section className="panel au-card au-decision">
      <div className="au-head">
        <h3>
          <Activity size={17} />
          上次判定
        </h3>
        {relevant && <small>{timeLabel(decision.time)}</small>}
      </div>
      {relevant ? (
        <>
          <div className="au-verdict" data-reply={reply}>
            <strong>{reply ? '建议回复' : '跳过'}</strong>
            <span>
              {decision.mode_label} · {decision.score == null ? '未评分' : '得分 ' + decision.score} / 门槛{' '}
              {decision.threshold ?? '—'}
            </span>
          </div>
          <p>{reasons[decision.reason] || decision.reason || (reply ? '满足接话条件' : '未满足接话条件')}</p>
          {!!decision.hits?.length && (
            <ul>
              {decision.hits.map(({ name, score }, i) => (
                <li key={i}>
                  <span>{name}</span>
                  <b>
                    {score > 0 && '+'}
                    {score}
                  </b>
                </li>
              ))}
            </ul>
          )}
        </>
      ) : (
        <p>{chat ? '这个群暂无判定记录' : '选择目标群后查看判定结果'}</p>
      )}
    </section>
  )
}

function Drafts({ chat, checked, notify }: { chat: string; checked: string; notify: Notify }) {
  const [rows, setRows] = useState<Draft[]>([])
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState('')
  const [reload, setReload] = useState(0)
  useEffect(() => {
    if (!chat) return
    let live = true
    setLoading(true)
    api<{ items: Draft[] }>('/v1/records?chat=' + encodeURIComponent(chat) + '&limit=100')
      .then((data) => {
        if (!live) return
        setError('')
        setRows(data.items.filter((r) => r.kind === 'draft' && r.chat === chat).slice(0, 5))
      })
      .catch((e) => {
        if (live) setError(err(e))
      })
      .finally(() => {
        if (live) setLoading(false)
      })
    return () => {
      live = false
    }
  }, [chat, checked, reload])
  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text)
      notify('草稿已复制')
    } catch {
      notify('无法访问剪贴板，请选中文字复制', true)
    }
  }
  return (
    <section className="panel au-card au-drafts">
      <div className="au-head">
        <h3>最近草稿</h3>
        <button
          className="au-refresh"
          type="button"
          disabled={loading || !chat}
          onClick={() => setReload((r) => r + 1)}
          aria-label="刷新草稿"
        >
          <RefreshCw size={15} className={loading ? 'au-spin' : ''} />
        </button>
      </div>
      {chat && <p className="au-draft-chat">{chat} · 从最近 100 条记录中选取</p>}
      {error ? (
        <p className="au-warning" role="alert">
          {error}
        </p>
      ) : rows.length ? (
        <ol>
          {rows.map((r) => (
            <li key={r.id}>
              <div>
                <time dateTime={r.time}>{timeLabel(r.time)}</time>
                <button onClick={() => copy(r.text)} type="button">
                  <Copy size={13} />
                  复制
                </button>
              </div>
              <p>{r.text}</p>
            </li>
          ))}
        </ol>
      ) : (
        <div className="au-empty">
          <FileText size={25} />
          {!chat ? '选择目标群后查看草稿' : loading ? '正在读取草稿…' : '这个群还没有回复草稿'}
        </div>
      )}
      {rows.length > 0 && <small>自动发送也会保留草稿，请在投递记录中核对发送结果。</small>}
    </section>
  )
}

export function Automation({ live, overview, onChange, notify }: Props) {
  const known = modes.some((m) => m.id === overview?.rule?.mode)
  const remote: Rule = known ? { ...initial, ...overview.rule } : initial
  const [saved, setSaved] = useState<Rule>(remote)
  const [edit, setEdit] = useState<Rule>(saved)
  // A blank input is invalid. Only this explicit switch or a persisted empty
  // trigger opts into processing ordinary group messages.
  const [withoutTrigger, setWithoutTrigger] = useState(saved.trigger === '')
  const previousTrigger = useRef(saved.trigger || initial.trigger)
  const [conflict, setConflict] = useState(false)
  const [pending, setPending] = useState<'save' | 'stop' | ''>('')
  const [confirmation, setConfirmation] = useState('')
  const [error, setError] = useState('')
  const last = useRef(saved)
  const dialog = useRef<HTMLDialogElement>(null)
  const persona = edit.strategy === 'persona'
  // Don't persist a partially edited trigger as an opt-in to every message.
  const candidate: Rule = persona
    ? { ...saved, strategy: 'persona', mode: edit.mode, chat: edit.chat, self_name: edit.self_name || '' }
    : { ...edit, self_name: edit.chat === saved.chat ? saved.self_name : '' }
  const dirty = !same(candidate, saved) || (!persona && withoutTrigger !== (saved.trigger === ''))
  const { policy, error: policyError } = usePolicy(persona ? edit.chat : '', overview)
  const policyVersion = JSON.stringify(policy)
  const policyUnavailable = persona && edit.mode !== 'off' && (!policy || !!policyBlock(policy))
  const monitor = overview?.monitor
  const groupError = checkGroup(live)
  const targetReady = !groupError && live?.active === edit.chat
  const models = overview?.models
  const activeModel = models?.profiles?.find((m: { id: string }) => m.id === models.active_id)
  const checkModel = models && !activeModel?.configured
  const mode = modes.find((m) => m.id === edit.mode) ?? modes[0]
  const nameError = persona ? selfNameError(edit.self_name) : ''
  const fieldsError = persona
    ? nameError
    : !withoutTrigger && !validTrigger(edit.trigger)
      ? '触发词需为 2 到 32 个字，首尾不能包含空格。'
      : !Number.isInteger(edit.cooldown) || edit.cooldown < 30 || edit.cooldown > 3600
        ? '请输入 30 到 3600 之间的整数秒数。'
        : ''
  const blocking = conflict
    ? '规则已在其他窗口更新。请取消编辑，再核对最新设置。'
    : fieldsError ||
      (edit.mode !== 'off' &&
        (groupError ||
          (!targetReady && '请选择已核对的当前群') ||
          (checkModel && '请先在模型管理中配置当前模型'))) ||
      ''

  // A refresh may update the activity indicator, but must not silently replace
  // an unsaved rule or retarget the editor when someone switches chats.
  useEffect(() => {
    if (!known || pending || same(last.current, remote)) return
    last.current = remote
    setSaved(remote)
    if (dirty && !same(candidate, remote)) setConflict(true)
    else {
      setEdit(remote)
      setWithoutTrigger(remote.trigger === '')
      setConflict(false)
    }
    dialog.current?.close()
    setConfirmation('')
  }, [remote, known, pending, dirty, candidate])
  useEffect(() => {
    if (!known || !targetReady) dialog.current?.close()
  }, [known, targetReady])
  useEffect(() => {
    // If the policy changes, the operator needs to review the new terms.
    dialog.current?.close()
  }, [policyVersion])

  function patch(changes: Partial<Rule>) {
    setEdit((prev) => ({ ...prev, ...changes }))
    setError('')
    setConfirmation('')
  }
  function reset() {
    setConflict(false)
    setWithoutTrigger(saved.trigger === '')
    patch(saved)
  }
  function toggleTrigger(skip: boolean) {
    if (skip && validTrigger(edit.trigger)) previousTrigger.current = edit.trigger
    setWithoutTrigger(skip)
    patch({ trigger: skip ? '' : previousTrigger.current })
  }
  async function save(stop = false) {
    if (pending || (!stop && (!known || !dirty || blocking || policyUnavailable))) return
    const next: Rule = stop ? { ...saved, mode: 'off' } : candidate
    if (next.mode === 'auto' && (!dialog.current?.open || confirmation !== next.chat)) return
    setPending(stop ? 'stop' : 'save')
    setError('')
    dialog.current?.close()
    setConfirmation('')
    try {
      const body = { rule: next, confirm_chat: next.mode === 'auto' ? confirmation : undefined }
      const data = await api<{ rule: Rule }>('/v1/rule', body)
      const confirmed = { self_name: '', ...data.rule }
      if (!data.rule || !same(confirmed, next)) throw new Error('服务返回的规则与提交内容不同，请刷新核对。')
      setSaved(confirmed)
      setEdit(confirmed)
      setWithoutTrigger(confirmed.trigger === '')
      setConflict(false)
      notify(next.mode === 'off' ? '接话已关闭' : next.mode === 'draft' ? '已启用草稿模式' : '已启用自动发送')
    } catch (e) {
      setError(err(e))
      notify(stop ? '未确认已关闭，请立即核对接话状态' : err(e), true)
    } finally {
      setPending('')
      onChange()
    }
  }
  function apply() {
    if (edit.mode !== 'auto') return void save()
    setConfirmation('')
    dialog.current?.showModal()
  }

  const running = saved.mode !== 'off'
  const status = running ? (same(saved, remote) && monitor?.status) || '等待核对当前群' : '接话已关闭'
  return (
    <div className="au-root">
      <section className="panel au-status" aria-label="接话状态">
        <div className={'au-pulse' + (running ? ' is-live' : '')}>
          <Activity size={21} />
        </div>
        <div className="au-state" role="status">
          <strong>{known ? status : '正在核对接话状态'}</strong>
          <span>
            {running && (
              <>
                {saved.mode === 'auto' ? '自动发送' : '仅生成草稿'} · {saved.chat} ·{' '}
                {saved.strategy === 'persona'
                  ? '人格与评分 · '
                  : saved.trigger === ''
                    ? '无需触发词 · '
                    : '触发词 · '}
              </>
            )}
            {running && monitor?.checked
              ? '上次检查 ' + timeLabel(monitor.checked)
              : '只监听当前打开的目标群'}
          </span>
        </div>
        <button
          className="btn au-stop"
          type="button"
          disabled={!!pending || !running}
          onClick={() => save(true)}
        >
          <OctagonPause size={16} />
          {pending === 'stop' ? '正在停止…' : '立即停止'}
        </button>
      </section>

      <div className="au-grid">
        <section className="panel au-card au-editor">
          <div className="au-head">
            <h3>接话规则</h3>
            {!persona && (
              <a href="/classic#talk">
                经典规则
                <ArrowUpRight size={14} />
              </a>
            )}
          </div>
          <fieldset disabled={!!pending || !known}>
            <div className="au-modes" role="group" aria-label="选择接话模式">
              {modes.map(({ id, label, icon: Icon }) => (
                <button
                  key={id}
                  aria-pressed={edit.mode === id}
                  type="button"
                  onClick={() => patch({ mode: id })}
                >
                  <Icon size={16} />
                  {label}
                </button>
              ))}
            </div>
            <p className={'au-mode-hint' + (edit.mode === 'auto' ? ' au-caution' : '')}>{mode.hint}</p>

            <div className="au-target">
              <strong>目标群</strong>
              <div className="au-group">
                <span>
                  <UsersRound size={19} />
                </span>
                <div>
                  <b>{edit.chat || '尚未选择'}</b>
                  <small>
                    {groupError || (targetReady ? '与微信当前群一致' : '当前打开 · ' + live?.active)}
                  </small>
                </div>
                {targetReady ? (
                  <span className="au-ok">
                    <Check size={14} />
                    已核对
                  </span>
                ) : (
                  <button
                    type="button"
                    className="btn"
                    disabled={!!groupError || !live}
                    onClick={() =>
                      live &&
                      !groupError &&
                      patch({
                        chat: live.active,
                        self_name: live.active === saved.chat ? saved.self_name : '',
                      })
                    }
                  >
                    使用当前群
                  </button>
                )}
              </div>
            </div>

            <div className="au-strategies" role="group" aria-label="选择接话策略">
              <button type="button" aria-pressed={persona} onClick={() => patch({ strategy: 'persona' })}>
                <Bot size={17} />
                人格与评分
              </button>
              <button type="button" aria-pressed={!persona} onClick={() => patch({ strategy: 'simple' })}>
                <SlidersHorizontal size={16} />
                简单规则
              </button>
            </div>
            {persona ? (
              <>
                <div className="au-self-name">
                  <div className="au-head">
                    <label htmlFor="au-self-name">我在本群的昵称</label>
                    <small>选填 · {Array.from(edit.self_name || '').length} / 64</small>
                  </div>
                  {/* Retain pasted newlines for validation instead of silently joining two names. */}
                  <textarea
                    id="au-self-name"
                    className="input"
                    rows={1}
                    wrap="off"
                    disabled={!edit.chat}
                    autoComplete="off"
                    placeholder={edit.chat ? '填写本群名片中的昵称，不含 @' : '请先选择目标群'}
                    aria-invalid={!!nameError}
                    aria-describedby={nameError ? 'au-self-error' : 'au-self-help'}
                    value={edit.self_name ?? ''}
                    onChange={(e) => patch({ self_name: e.target.value })}
                  />
                  {nameError && (
                    <p id="au-self-error" className="au-warning" role="alert">
                      {nameError}
                    </p>
                  )}
                  <small id="au-self-help">
                    只用于匹配明确 @
                    本人的消息，单独提到昵称不算点名。群名片变更后请在这里更新。留空也可启用，普通提问按本群评分策略处理。
                  </small>
                </div>
                <PolicyDetails policy={policy} chat={edit.chat} error={policyError} refresh={onChange} />
              </>
            ) : (
              <>
                <div className="au-trigger-option" data-enabled={withoutTrigger}>
                  <label>
                    <input
                      type="checkbox"
                      checked={withoutTrigger}
                      onChange={(e) => toggleTrigger(e.target.checked)}
                    />
                    无需触发词
                  </label>
                  {withoutTrigger && (
                    <p role="status">
                      仅识别该群其他成员的单行文字，普通消息也会触发回复。冷却期内的新消息会跳过。
                    </p>
                  )}
                </div>
                <div className="au-fields">
                  <label>
                    触发词
                    <input
                      className="input"
                      value={edit.trigger}
                      disabled={withoutTrigger}
                      autoComplete="off"
                      placeholder={withoutTrigger ? '无需触发词' : '2–32 个字'}
                      onChange={(e) => patch({ trigger: e.target.value })}
                    />
                  </label>
                  <label>
                    冷却时间（秒）
                    <input
                      className="input"
                      type="number"
                      min={30}
                      max={3600}
                      step={1}
                      value={edit.cooldown || ''}
                      onChange={(e) => patch({ cooldown: Number(e.target.value) })}
                    />
                  </label>
                </div>
                <div className="au-sample">
                  示例 {!withoutTrigger && <span>{edit.trigger || '触发词'}</span>} 今天有哪些交接事项？
                </div>
                <label className="au-instruction">
                  <span>
                    回复要求 <small>{edit.instruction.length} / 1200</small>
                  </span>
                  <textarea
                    className="input"
                    rows={4}
                    maxLength={1200}
                    value={edit.instruction}
                    placeholder="例如，先回答问题，再列出下一步。不确定的事项请提醒对方核实。"
                    onChange={(e) => patch({ instruction: e.target.value })}
                  />
                </label>
              </>
            )}
          </fieldset>
          {(error || (blocking && blocking !== nameError)) && (
            <p className="au-warning" role="alert">
              <CircleAlert size={15} />
              {error || blocking}
            </p>
          )}
          <div className="au-actions">
            <span>{!known ? '等待同步' : dirty ? '有未保存的修改' : '已与当前设置同步'}</span>
            <button
              className="btn"
              type="button"
              disabled={!!pending || (!dirty && !conflict)}
              onClick={reset}
            >
              取消编辑
            </button>
            <button
              className="btn primary"
              type="button"
              disabled={!!pending || !dirty || !known || !!blocking || policyUnavailable}
              onClick={apply}
            >
              {pending === 'save' ? (
                <>
                  <LoaderCircle className="au-spin" size={15} />
                  正在保存
                </>
              ) : edit.mode === 'auto' ? (
                '核对并开启'
              ) : (
                '保存规则'
              )}
            </button>
          </div>
        </section>
        <div className="au-side">
          {persona && <LastDecision decision={monitor?.last_decision} chat={edit.chat} />}
          <section className="panel au-card au-guide">
            <div className="au-head">
              <h3>
                <ShieldCheck size={17} />
                接话条件
              </h3>
            </div>
            <p>
              <Bot size={15} />
              <span>当前模型</span>
              <strong>{activeModel?.name || activeModel?.model || '未配置'}</strong>
            </p>
            <ul>
              <li>请保持目标群打开、输入框为空。工作台不会自动切换群聊或补回积压消息。</li>
              <li>
                只处理最新一条能识别发件人的单行文字。
                {persona
                  ? '根据群策略判断是否接话。'
                  : withoutTrigger
                    ? '无需在消息开头加触发词。'
                    : '触发词须在开头，后面要有问题。'}
              </li>
              <li>
                {persona
                  ? '符合条件的消息交给当前模型，按已设人格生成回复。工作台不额外设置冷却时间。'
                  : '匹配的内容会交给当前模型。冷却期结束后只处理新消息。'}
              </li>
            </ul>
          </section>
          <Drafts key={edit.chat} chat={edit.chat} checked={monitor?.checked ?? ''} notify={notify} />
        </div>
      </div>
      <dialog
        className="au-dialog"
        ref={dialog}
        aria-labelledby="au-confirm-title"
        onClose={() => setConfirmation('')}
      >
        <h3 id="au-confirm-title">确认开启自动发送</h3>
        <p>开启后，模型生成的回复将直接发到这个群，无需逐条确认。请再次核对完整群名。</p>
        {persona && policy ? (
          <p className="au-caution">
            {acceptsOrdinary(policy)
              ? '被提及或评分达标的普通消息都可能触发自动发送。'
              : '仅在被提及时自动接话。'}
          </p>
        ) : (
          withoutTrigger && <p className="au-caution">无需触发词。其他成员的普通单行文字也会触发自动发送。</p>
        )}
        <div className="au-summary">
          <strong>{edit.chat}</strong>
          {persona && edit.self_name && <span>匹配 @{edit.self_name}</span>}
          {persona && policy ? (
            <span>
              <Bot size={14} />
              {policy.agent_name} · {policy.mode_label} · 门槛 {policy.threshold} 分
            </span>
          ) : (
            <span>
              <Clock3 size={14} />
              冷却 {edit.cooldown} 秒
            </span>
          )}
        </div>
        <label>
          请输入完整群名
          <input
            className="input"
            value={confirmation}
            autoComplete="off"
            autoFocus
            onChange={(e) => setConfirmation(e.target.value)}
          />
        </label>
        {blocking && (
          <p className="au-warning" role="alert">
            {blocking}
          </p>
        )}
        <div className="au-actions">
          <button className="btn" type="button" onClick={() => dialog.current?.close()}>
            返回修改
          </button>
          <button
            className="btn primary"
            type="button"
            disabled={
              !known ||
              !targetReady ||
              !!pending ||
              !!blocking ||
              policyUnavailable ||
              confirmation !== edit.chat
            }
            onClick={() => save()}
          >
            确认开启自动发送
          </button>
        </div>
      </dialog>
    </div>
  )
}
