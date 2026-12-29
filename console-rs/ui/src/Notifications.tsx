import { useEffect, useRef, useState } from 'react'
import {
  ArrowUpRight,
  Bell,
  Check,
  ChevronDown,
  CircleAlert,
  Clock3,
  KeyRound,
  MessageSquare,
  Play,
  QrCode,
  RefreshCw,
  Save,
  ShieldCheck,
  Webhook,
  X,
} from 'lucide-react'
import { api, pageData, timeLabel, type Notify } from './api'
import './notifications.css'

type Channel = 'clawbot_http' | 'generic_webhook'
type Preferences = {
  notify_enabled: boolean
  recovery_notify_enabled: boolean
  notify_template: string
  notify_repeat_minutes: number
}
type Guard = Preferences & {
  enabled: boolean
  notify_channel: Channel
  notify_target: string
  notify_token_configured: boolean
  notify_webhook_configured?: boolean
}
type Config = { config: { login_guard: Guard } }
type State = {
  enabled: boolean
  phase: string
  notify_count: number
  notify_configured: boolean
  last_checked_at: string
  last_notify_at: string
  last_notify_result?: { ok?: boolean }
}
type Bot = { bot_id: string; api_token_configured: boolean }
type Clawbot = {
  running: boolean
  exists: boolean
  port: number
  bots: Bot[]
  login_log?: { text?: string; updated_at?: number }
}
type Action = 'preferences' | 'webhook' | 'start' | 'login' | 'apply'
type Confirmation = { kind: Action; title: string; detail: string; button: string }
const phases: Record<string, string> = {
  online: '微信在线',
  paused: '检查暂停',
  suspected_logout: '疑似掉线',
  waiting_mobile_confirm: '等待手机确认',
  error: '检查失败',
  notify_failed: '通知失败',
}
const preferences = (g: Guard): Preferences => ({
  notify_enabled: g.notify_enabled,
  recovery_notify_enabled: g.recovery_notify_enabled,
  notify_template: g.notify_template,
  notify_repeat_minutes: g.notify_repeat_minutes,
})
const channelName = (c: Channel) => (c === 'generic_webhook' ? 'Webhook' : 'Clawbot')
const emptyHook = { url: '', token: '', target: '', clear: false }

function validAddress(raw: string) {
  try {
    const u = new URL(raw)
    return ['http:', 'https:'].includes(u.protocol) && !u.username && !u.password && !u.hash
  } catch {
    return false
  }
}

// Recreate the terminal's half-block grid without relying on installed fonts.
function LoginCode({ text }: { text: string }) {
  const [invert, setInvert] = useState(false)
  const lines = text
    .split('\n')
    .filter((line) => /^[ ▀▄█░▒▓■□⬛⬜]{12,240}$/u.test(line))
    .slice(-120)
  if (lines.length < 8) return <small>正在等待二维码，可刷新状态查看进度。</small>
  const cells = lines.map((line) => Array.from(line))
  const width = Math.max(...cells.map((line) => line.length))
  const height = cells.length * 2
  const dark = cells[0].filter((c) => /[█▓■⬛]/u.test(c)).length > width / 2
  const pixels: string[] = []
  cells.forEach((line, y) =>
    line.forEach((ch, x) => {
      if (/[ ░□⬜]/u.test(ch)) return
      pixels.push('M' + x + ' ' + (y * 2 + Number(ch === '▄')) + 'h1v' + (/[▀▄]/.test(ch) ? 1 : 2) + 'h-1Z')
    }),
  )
  const negative = dark !== invert
  return (
    <div className="nt-code">
      <svg
        role="img"
        aria-label="Clawbot 登录二维码"
        viewBox={[-4, -4, width + 8, height + 8].join(' ')}
        shapeRendering="crispEdges"
      >
        <rect width={width} height={height} fill={negative ? '#000' : '#fff'} />
        <path stroke="none" fill={negative ? '#fff' : '#000'} d={pixels.join('')} />
      </svg>
      <button className="link" type="button" onClick={() => setInvert(!invert)}>
        切换二维码黑白
      </button>
    </div>
  )
}

export function Notifications({ notify }: { notify: Notify }) {
  const [saved, setSaved] = useState<Guard>()
  const [edit, setEdit] = useState<Preferences>({
    notify_enabled: false,
    recovery_notify_enabled: false,
    notify_template: '',
    notify_repeat_minutes: 0,
  })
  const [guard, setGuard] = useState<State>()
  const [bot, setBot] = useState<Clawbot>()
  const [channel, setChannel] = useState<Channel>('clawbot_http')
  const [hook, setHook] = useState(emptyHook)
  const [selected, setSelected] = useState('')
  const [loading, setLoading] = useState(true)
  const [busy, setBusy] = useState(false)
  const [guardPending, setGuardPending] = useState(true)
  const [botPending, setBotPending] = useState(true)
  const [configError, setConfigError] = useState(false)
  const chosen = useRef(false)
  const [login, setLogin] = useState<{ prior: number; until: number }>()
  const [confirm, setConfirm] = useState<Confirmation | null>(null)
  const dialog = useRef<HTMLDialogElement>(null)
  const version = useRef(0)

  function install(g: Guard) {
    setSaved(g)
    setEdit(preferences(g))
    if (!chosen.current) setChannel(g.notify_channel)
    setHook({ ...emptyHook, target: g.notify_channel === 'generic_webhook' ? g.notify_target : '' })
    setSelected('')
  }
  function refresh(config = false, fresh = true) {
    const id = ++version.current
    if (config) {
      setLoading(true)
      setConfigError(false)
      pageData<Config>('/api/status-lite', fresh)
        .then((data) => {
          if (id !== version.current) return
          const g = data.config?.login_guard
          if (!g || typeof g.notify_template !== 'string') throw new Error('缺少提醒设置')
          install(g)
        })
        .catch(() => {
          if (id === version.current) setConfigError(true)
        })
        .finally(() => {
          if (id === version.current) setLoading(false)
        })
    }
    // Docker status can be much slower than reading the saved settings.
    // Each section updates independently so it never stalls another section.
    setGuardPending(true)
    setBotPending(true)
    api<{ login_guard: State }>('/api/login-guard/state')
      .then((data) => data.login_guard)
      .catch(() => undefined)
      .then((state) => {
        if (id !== version.current) return
        setGuard(state)
        setGuardPending(false)
      })
    api<{ clawbot: Clawbot }>('/api/clawbot/status')
      .then((data) => data.clawbot)
      .catch(() => undefined)
      .then((state) => {
        if (id !== version.current) return
        setBot(state)
        setBotPending(false)
      })
  }
  useEffect(() => {
    refresh(true, false)
    return () => {
      version.current++
    }
  }, [])
  useEffect(() => {
    if (!login) return
    let live = true
    let pending = false
    const timer = window.setInterval(async () => {
      if (Date.now() >= login.until) {
        setLogin(undefined)
        return
      }
      if (pending || document.hidden) return
      pending = true
      try {
        const { clawbot } = await api<{ clawbot: Clawbot }>('/api/clawbot/status')
        if (live) setBot(clawbot)
      } catch {
        if (live) {
          setLogin(undefined)
          notify('无法刷新扫码状态，请检查 Clawbot 服务。', true)
        }
      } finally {
        pending = false
      }
    }, 3000)
    return () => {
      live = false
      window.clearInterval(timer)
    }
  }, [login])
  useEffect(() => {
    if (confirm) dialog.current?.showModal()
    else dialog.current?.close()
  }, [confirm])

  const active = guard?.enabled ?? saved?.enabled
  const configured = saved?.notify_webhook_configured ?? guard?.notify_configured ?? false
  const existingHook = saved?.notify_channel === 'generic_webhook' && configured
  const dirty = !!saved && JSON.stringify(preferences(saved)) !== JSON.stringify(edit)
  const hookDirty = !!(
    hook.url ||
    hook.token ||
    hook.clear ||
    hook.target !== (existingHook ? saved.notify_target : '')
  )
  const channelDirty = dirty || hookDirty
  const replacing = !!hook.url.trim()
  const currentBot = bot?.bots.find((item) => item.bot_id === selected && item.api_token_configured)
  const invalid =
    !edit.notify_template.trim() ||
    !Number.isInteger(edit.notify_repeat_minutes) ||
    edit.notify_repeat_minutes < 1 ||
    edit.notify_repeat_minutes > 1440
  const invalidAddress = replacing ? !validAddress(hook.url.trim()) : !existingHook
  const invalidToken = /[\r\n]/.test(hook.token)
  const phase = guardPending
    ? '核对中'
    : !guard
      ? '状态不可用'
      : !active
        ? '守护已关闭'
        : phases[guard.phase] || '等待检查'
  const warning = active ? '当前守护已启用，满足条件时会自动通知。' : '守护仍保持关闭，可在系统设置中开启。'
  const locked = busy || loading || !saved || configError
  const checking = loading || guardPending || botPending

  async function execute(kind: Action) {
    if (locked || !saved) return
    setConfirm(null)
    setBusy(true)
    try {
      if (kind === 'preferences' || kind === 'webhook') {
        const update =
          kind === 'preferences'
            ? {
                ...edit,
                notify_template: edit.notify_template.trim(),
                notify_token_configured: true,
              }
            : {
                notify_channel: 'generic_webhook',
                notify_target: hook.target.trim(),
                ...(replacing && { notify_webhook_url: hook.url.trim() }),
                ...(hook.token.trim() && { notify_token: hook.token.trim() }),
                notify_token_configured: !replacing && !hook.clear && saved.notify_token_configured,
              }
        const result = await api<Config>('/api/config', {
          _save_source: 'notifications',
          login_guard: update,
        })
        const g = result.config.login_guard
        setSaved(g)
        if (kind === 'preferences') setEdit(preferences(g))
        else setHook({ ...emptyHook, target: g.notify_target })
        notify(kind === 'preferences' ? '已保存提醒设置' : '已保存 Webhook')
      } else if (kind === 'apply') {
        if (!currentBot || channelDirty) return
        const result = await api<Config>('/api/clawbot/apply', { bot_id: currentBot.bot_id })
        chosen.current = false
        install(result.config.login_guard)
        setLogin(undefined)
        notify('已将所选 Clawbot 账号用于掉线通知')
      } else {
        const response = await api<{ clawbot: Clawbot }>('/api/clawbot/' + kind, {})
        setBot(response.clawbot)
        if (kind === 'login') {
          setLogin({ prior: bot?.login_log?.updated_at || 0, until: Date.now() + 120000 })
          setSelected('')
        } else {
          notify('Clawbot 已启动')
        }
      }
      void refresh()
    } catch {
      notify('操作未确认，请刷新状态后再核对设置。', true)
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="nt-page">
      {configError && (
        <div className="errorbar" role="alert">
          通知设置读取失败，已暂停编辑。
          <button onClick={() => refresh(true)}>重试</button>
        </div>
      )}
      <section className="panel nt-summary">
        <div className="nt-symbol">
          <ShieldCheck size={22} />
        </div>
        <div className="nt-summary-copy">
          <div className="nt-line">
            <h3>登录守护</h3>
            <span className={'nt-tag' + (active && guard?.phase === 'online' ? ' nt-ok' : '')}>{phase}</span>
          </div>
          <p>
            {active === undefined
              ? '掉线与恢复提醒由 Agent 登录守护控制。'
              : active
                ? '检查结果来自守护服务，刷新仅查询状态。'
                : '通知仅随 Agent 登录守护运行。可先配置接收方式。'}
          </p>
        </div>
        <div className="nt-stats">
          <div>
            <small>当前渠道</small>
            <strong>{!saved ? '—' : configured ? channelName(saved.notify_channel) : '未配置'}</strong>
          </div>
          <div>
            <small>最近检查</small>
            <strong>{timeLabel(guard?.last_checked_at || '')}</strong>
          </div>
          <div>
            <small>最近提醒</small>
            <strong>{timeLabel(guard?.last_notify_at || '')}</strong>
          </div>
        </div>
        <div className="nt-actions">
          <button
            className="btn"
            disabled={busy || checking}
            onClick={() => refresh(!channelDirty)}
            title="只读取守护与通知服务状态"
          >
            <RefreshCw size={15} />
            {checking ? '检测中…' : '刷新状态'}
          </button>
          <a className="link" href="#settings">
            系统设置 <ArrowUpRight size={14} />
          </a>
        </div>
      </section>
      <div className="nt-grid">
        <section className="panel nt-card">
          <div className="nt-line">
            <MessageSquare size={18} />
            <h3>接收方式</h3>
          </div>
          <div className="nt-tabs" role="group" aria-label="配置接收方式">
            {(['clawbot_http', 'generic_webhook'] as Channel[]).map((c) => (
              <button
                key={c}
                disabled={busy}
                aria-pressed={channel === c}
                onClick={() => {
                  chosen.current = true
                  setChannel(c)
                }}
              >
                {c === 'generic_webhook' ? <Webhook size={15} /> : <QrCode size={15} />}
                {channelName(c)}
              </button>
            ))}
          </div>
          {channel === 'clawbot_http' ? (
            <div className="nt-stack">
              <div className="nt-between">
                <div>
                  <strong>Clawbot 服务</strong>
                  <p>
                    {bot
                      ? (bot.running ? '运行中' : bot.exists ? '已停止' : '未安装') + ' · 端口 ' + bot.port
                      : botPending
                        ? '检测中…'
                        : '无法读取服务状态'}
                  </p>
                </div>
                {bot &&
                  (bot.running ? (
                    <button
                      className="btn"
                      disabled={locked || botPending || !!login}
                      onClick={() =>
                        setConfirm({
                          kind: 'login',
                          title: '开始扫码登录？',
                          detail:
                            '将重新启动 Clawbot 登录进程，可能中断现有连接。二维码仅供本人扫描，登录后还需选择账号。',
                          button: '开始扫码',
                        })
                      }
                    >
                      <QrCode size={15} />
                      扫码登录
                    </button>
                  ) : (
                    <button
                      className="btn"
                      disabled={locked || botPending}
                      onClick={() =>
                        setConfirm({
                          kind: 'start',
                          title: '启动 Clawbot 服务？',
                          detail:
                            '将启动通知容器。首次创建时需要已安装的镜像和工作台所在的专用 Docker 网络。已有容器会沿用原网络设置。',
                          button: '确认启动',
                        })
                      }
                    >
                      <Play size={14} />
                      启动服务
                    </button>
                  ))}
              </div>
              {login && (
                <div className="nt-scan" aria-live="polite">
                  <div className="nt-between">
                    <strong>用微信扫码</strong>
                    <button className="iconbtn" aria-label="隐藏二维码" onClick={() => setLogin(undefined)}>
                      <X size={16} />
                    </button>
                  </div>
                  <LoginCode
                    text={(bot?.login_log?.updated_at || 0) > login.prior ? bot?.login_log?.text || '' : ''}
                  />
                  <p>每 3 秒查询一次，两分钟后停止。隐藏二维码不会注销账号。</p>
                </div>
              )}
              <label className="nt-field">
                接收账号
                <span className="nt-select">
                  <select
                    className="input"
                    disabled={locked || botPending || !bot?.bots.length}
                    value={selected}
                    onChange={(e) => setSelected(e.target.value)}
                  >
                    <option value="">
                      {bot?.bots.length ? '选择已登录账号' : botPending ? '检测中…' : '暂无可用账号'}
                    </option>
                    {bot?.bots.map((item, i) => (
                      <option
                        key={i}
                        value={item.bot_id}
                        disabled={!item.api_token_configured || !item.bot_id}
                      >
                        {item.bot_id || '无效账号'}
                        {item.api_token_configured ? '' : ' · 缺少凭据'}
                      </option>
                    ))}
                  </select>
                  <ChevronDown size={15} />
                </span>
              </label>
              <p>
                {configured && saved?.notify_channel === channel
                  ? '当前账号为 ' + (saved.notify_target || '自定义接收端')
                  : '扫码登录后选择账号，服务端会自动填写接收地址和凭据。'}
              </p>
              <div className="nt-footer">
                <small>{channelDirty ? '请先处理其他未保存的修改。' : '应用后会启用掉线通知。'}</small>
                <button
                  className="btn primary"
                  disabled={locked || botPending || channelDirty || !currentBot || !bot?.running}
                  onClick={() =>
                    setConfirm({
                      kind: 'apply',
                      title: '应用 Clawbot 账号？',
                      detail: '使用「' + selected + '」替换现有接收地址和凭据，并启用掉线通知。' + warning,
                      button: '确认应用',
                    })
                  }
                >
                  <Check size={15} />
                  应用账号
                </button>
              </div>
            </div>
          ) : (
            <div className="nt-stack">
              <label className="nt-field">
                Webhook 接收地址
                <input
                  className="input"
                  type="password"
                  autoComplete="new-password"
                  maxLength={1000}
                  placeholder={existingHook ? '已配置，留空保留原地址' : 'https://…'}
                  value={hook.url}
                  disabled={locked}
                  onChange={(e) => setHook({ ...hook, url: e.target.value, clear: false })}
                />
              </label>
              <label className="nt-field">
                接收目标
                <input
                  className="input"
                  placeholder="可选，按接收服务要求填写"
                  maxLength={200}
                  value={hook.target}
                  disabled={locked}
                  onChange={(e) => setHook({ ...hook, target: e.target.value })}
                />
              </label>
              <label className="nt-field">
                <span className="nt-line">
                  <KeyRound size={14} />
                  Bearer 令牌
                </span>
                <input
                  className="input"
                  type="password"
                  autoComplete="new-password"
                  maxLength={4096}
                  placeholder={
                    existingHook && saved.notify_token_configured && !replacing
                      ? '已配置，留空保留'
                      : '可选，不含 Bearer 前缀'
                  }
                  value={hook.token}
                  disabled={locked || hook.clear}
                  onChange={(e) => setHook({ ...hook, token: e.target.value })}
                />
              </label>
              {existingHook && saved.notify_token_configured && !replacing && (
                <label className="nt-line">
                  <input
                    type="checkbox"
                    checked={hook.clear}
                    disabled={locked}
                    onChange={(e) => setHook({ ...hook, clear: e.target.checked, token: '' })}
                  />
                  移除现有令牌
                </label>
              )}
              <p>接收服务会收到 JSON 格式的通知。更换地址需重新填写令牌，建议使用受信任的 HTTPS 服务。</p>
              <div className="nt-footer">
                <button
                  className="btn"
                  disabled={locked || !hookDirty}
                  onClick={() => setHook({ ...emptyHook, target: existingHook ? saved.notify_target : '' })}
                >
                  重置
                </button>
                <button
                  className="btn primary"
                  disabled={locked || !hookDirty || invalidAddress || invalidToken}
                  onClick={() =>
                    setConfirm({
                      kind: 'webhook',
                      title: '保存 Webhook 接收方式？',
                      detail:
                        '保存后使用此地址接收通知。' +
                        (replacing && !hook.token.trim() ? '新地址不携带原令牌。' : '') +
                        warning,
                      button: '确认保存',
                    })
                  }
                >
                  <Save size={15} />
                  保存 Webhook
                </button>
              </div>
              {replacing && invalidAddress && (
                <small role="alert">请检查 HTTP 或 HTTPS 地址，地址中不能包含登录凭据或片段。</small>
              )}
            </div>
          )}
        </section>
        <section className="panel nt-card">
          <div className="nt-line">
            <Bell size={18} />
            <h3>提醒设置</h3>
            {loading && <small role="status">正在核对已保存的设置</small>}
          </div>
          <div className="nt-stack">
            <label className="nt-between">
              <span>
                <strong>掉线通知</strong>
                <p>登录守护检测到掉线时提醒你。</p>
              </span>
              <input
                type="checkbox"
                role="switch"
                checked={edit.notify_enabled}
                disabled={locked}
                onChange={(e) => setEdit({ ...edit, notify_enabled: e.target.checked })}
              />
            </label>
            <label className="nt-between">
              <span>
                <strong>恢复通知</strong>
                <p>恢复在线后发送一次恢复提醒。</p>
              </span>
              <input
                type="checkbox"
                role="switch"
                checked={edit.recovery_notify_enabled}
                disabled={locked || !edit.notify_enabled}
                onChange={(e) => setEdit({ ...edit, recovery_notify_enabled: e.target.checked })}
              />
            </label>
            <label className="nt-between">
              <span className="nt-line">
                <Clock3 size={15} />
                重复提醒间隔
              </span>
              <span className="nt-interval">
                <input
                  className="input"
                  type="number"
                  min={1}
                  max={1440}
                  disabled={locked || !edit.notify_enabled}
                  value={edit.notify_repeat_minutes || ''}
                  onChange={(e) => setEdit({ ...edit, notify_repeat_minutes: Number(e.target.value) })}
                />
                分钟
              </span>
            </label>
            <label className="nt-field">
              <span className="nt-between">
                提醒文案<small>{edit.notify_template.length} / 1000</small>
              </span>
              <textarea
                className="input"
                rows={4}
                maxLength={1000}
                disabled={locked}
                value={edit.notify_template}
                onChange={(e) => setEdit({ ...edit, notify_template: e.target.value })}
              />
            </label>
            <p>发送时会补充掉线时间、检查结果和手机确认提示。</p>
            {!locked && (!configured || invalid) && (
              <div className="nt-note">
                <CircleAlert size={15} />
                <span>
                  {invalid
                    ? '请输入提醒文案，重复间隔须为 1 至 1440 的整数。'
                    : '尚未配置接收方式，暂时无法投递通知。'}
                </span>
              </div>
            )}
            <div className="nt-footer">
              <button
                className="btn"
                disabled={!dirty || locked}
                onClick={() => saved && setEdit(preferences(saved))}
              >
                还原
              </button>
              <button
                className="btn primary"
                disabled={locked || !dirty || invalid}
                onClick={() =>
                  setConfirm({
                    kind: 'preferences',
                    title: '保存提醒设置？',
                    detail: edit.notify_enabled
                      ? '不会发送测试消息。' + warning
                      : '掉线与恢复通知都将暂停，守护的登录设置保持不变。',
                    button: '确认保存',
                  })
                }
              >
                <Save size={15} />
                保存设置
              </button>
            </div>
          </div>
        </section>
      </div>
      <dialog
        ref={dialog}
        className="nt-dialog"
        aria-labelledby="nt-confirm-title"
        onCancel={() => setConfirm(null)}
      >
        <h3 id="nt-confirm-title">{confirm?.title}</h3>
        <p>{confirm?.detail}</p>
        <div className="nt-actions">
          <button className="btn" autoFocus onClick={() => setConfirm(null)}>
            取消
          </button>
          <button
            className="btn primary"
            disabled={!confirm || busy}
            onClick={() => confirm && execute(confirm.kind)}
          >
            {confirm?.button}
          </button>
        </div>
      </dialog>
    </div>
  )
}
