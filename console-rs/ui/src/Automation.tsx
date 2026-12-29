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
  UsersRound,
  Zap,
} from 'lucide-react'
import { api, timeLabel } from './api'
import type { Live, Notify } from './api'
import './automation.css'

type Rule = {
  mode: 'off' | 'draft' | 'auto'
  chat: string
  trigger: string
  instruction: string
  cooldown: number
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
const initial: Rule = { mode: 'off', chat: '', trigger: '小助手', instruction: '', cooldown: 120 }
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
  const [conflict, setConflict] = useState(false)
  const [pending, setPending] = useState<'save' | 'stop' | ''>('')
  const [confirmation, setConfirmation] = useState('')
  const [error, setError] = useState('')
  const last = useRef(saved)
  const dialog = useRef<HTMLDialogElement>(null)
  const dirty = !same(edit, saved)
  const monitor = overview?.monitor
  const groupError = checkGroup(live)
  const targetReady = !groupError && live?.active === edit.chat
  const models = overview?.models
  const activeModel = models?.profiles?.find((m: { id: string }) => m.id === models.active_id)
  const checkModel = models && !activeModel?.configured
  const mode = modes.find((m) => m.id === edit.mode) ?? modes[0]
  const triggerLength = Array.from(edit.trigger).length
  const fieldsError =
    triggerLength < 2 || triggerLength > 32 || edit.trigger.trim() !== edit.trigger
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
    if (dirty && !same(edit, remote)) setConflict(true)
    else {
      setEdit(remote)
      setConflict(false)
    }
    dialog.current?.close()
    setConfirmation('')
  }, [remote, known, pending, dirty, edit])
  useEffect(() => {
    if (!known || !targetReady) dialog.current?.close()
  }, [known, targetReady])

  function patch(changes: Partial<Rule>) {
    setEdit((prev) => ({ ...prev, ...changes }))
    setError('')
    setConfirmation('')
  }
  function reset() {
    setConflict(false)
    patch(saved)
  }
  async function save(stop = false) {
    if (pending || (!stop && (!known || !dirty || blocking))) return
    const next: Rule = stop ? { ...saved, mode: 'off' } : edit
    if (next.mode === 'auto' && (!dialog.current?.open || confirmation !== next.chat)) return
    setPending(stop ? 'stop' : 'save')
    setError('')
    dialog.current?.close()
    setConfirmation('')
    try {
      const body = { rule: next, confirm_chat: next.mode === 'auto' ? confirmation : undefined }
      const data = await api<{ rule: Rule }>('/v1/rule', body)
      if (!data.rule || !same(data.rule, next)) throw new Error('服务返回的规则与提交内容不同，请刷新核对。')
      setSaved(data.rule)
      setEdit(data.rule)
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
            <a href="/classic#talk">
              经典规则
              <ArrowUpRight size={14} />
            </a>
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
                    onClick={() => live && !groupError && patch({ chat: live.active })}
                  >
                    使用当前群
                  </button>
                )}
              </div>
            </div>

            <div className="au-fields">
              <label>
                触发词
                <input
                  className="input"
                  value={edit.trigger}
                  autoComplete="off"
                  placeholder="2–32 个字"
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
              示例 <span>{edit.trigger || '触发词'}</span> 今天有哪些交接事项？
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
          </fieldset>
          {(error || blocking) && (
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
              disabled={!!pending || !dirty || !known || !!blocking}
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
              <li>只处理最新一条能识别发件人的单行文字。触发词须在开头，后面要有问题。</li>
              <li>命中后将问题交给当前模型。冷却期间不重复触发，结束后只处理新消息。</li>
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
        <p>开启后，模型生成的回复将直接发到这个群，无需逐条确认。</p>
        <div className="au-summary">
          <strong>{edit.chat}</strong>
          <span>
            <Clock3 size={14} />
            冷却 {edit.cooldown} 秒
          </span>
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
            disabled={!known || !targetReady || !!pending || !!blocking || confirmation !== edit.chat}
            onClick={() => save()}
          >
            确认开启自动发送
          </button>
        </div>
      </dialog>
    </div>
  )
}
