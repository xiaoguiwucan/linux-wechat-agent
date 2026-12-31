import { useEffect, useState } from 'react'
import type { ReactNode } from 'react'
import {
  ArrowUpRight,
  Check,
  CircleAlert,
  Clock3,
  Database,
  Info,
  LoaderCircle,
  Monitor,
  Moon,
  RefreshCw,
  Server,
  ShieldCheck,
  Sunrise,
  Trash2,
} from 'lucide-react'
import { api, pageData, desktopLink, timeLabel } from './api'
import { archiveNotices } from './historySource'
import './settings.css'

type Policy = {
  auto_login: boolean
  nightly_restart: boolean
  delay_seconds: number
  start_time: string
  stop_time: string
}
type DesktopState = { settings: Policy; running: boolean; timezone: string }
type Guard = {
  enabled: boolean
  auto_click_relogin: boolean
  check_interval_seconds: number
  offline_confirmations: number
  recovery_confirmations: number
  relogin_grace_seconds: number
  relogin_cooldown_seconds: number
  relogin_max_attempts: number
  stale_sync_minutes: number
  notify_enabled: boolean
  recovery_notify_enabled: boolean
  notify_repeat_minutes: number
}
type GuardStatus = { phase?: string; last_checked_at?: string }
type Config = { config: { login_guard: Guard }; login_guard?: GuardStatus }
const phases: Record<string, string> = {
  disabled: '守护已关闭',
  online: '微信在线',
  offline: '已确认掉线',
  qr_required: '需要扫码登录',
  recovering: '正在确认恢复',
  suspected_logout: '疑似掉线，请核对微信窗口',
  clicked_login: '已点击登录',
  waiting_mobile_confirm: '已点击登录，等待手机确认',
  notify_failed: '通知失败，请检查通知设置',
  paused: '守护已暂停',
  error: '登录操作失败，请检查微信桌面',
  unknown: '暂时无法判断登录状态',
}
function lastCheck(state?: GuardStatus) {
  if (!state?.phase) return '暂无检查结果'
  const time = state.last_checked_at ? timeLabel(state.last_checked_at) + ' · ' : ''
  return time + (phases[state.phase] || '暂时无法判断登录状态')
}
type Overview = {
  version: string
  archive?: { ready?: boolean; sync_state?: string; messages?: number; chats?: number; sync_time?: string }
}
type Controller = {
  ok: boolean
  backend: string
  latency_ms?: number
  controller?: {
    available: boolean
    login_window: boolean
    window?: { width: number; height: number }
    accessibility?: { available: boolean; input: boolean; search: boolean }
    fallback_reason?: string
  }
}
type Service = {
  id: string
  name: string
  port?: number
  health?: { ok: boolean; stale?: boolean; latency_ms?: number; age_seconds?: number }
  container?: { available: boolean; ok: boolean; restart_count?: number; status?: string; image?: string }
}
type Suite = { services: Service[] }
type Tone = 'good' | 'warning' | 'quiet'
const errorText = (e: unknown) => (e instanceof Error ? e.message : '请求未完成，请稍后重试')
const isOn = (p?: Policy) => !!p && (p.auto_login || p.nightly_restart)
const int = (n: number, low: number, high: number) => Number.isInteger(n) && n >= low && n <= high
const minutes = (v: string) =>
  /^(?:[01]\d|2[0-3]):[0-5]\d$/.test(v) ? Number(v.slice(0, 2)) * 60 + Number(v.slice(3)) : NaN
const duration = (n: number) =>
  n < 60 ? n + ' 分钟' : Math.floor(n / 60) + ' 小时' + (n % 60 ? ' ' + (n % 60) + ' 分钟' : '')

// Keep the editing state limited to this form. Other settings, including
// webhook targets, must never be overwritten from an old status snapshot.
function guardFields({ config }: Config): Guard {
  const g = config?.login_guard
  if (typeof g?.enabled !== 'boolean') throw new Error('未能读取登录守护设置')
  return {
    enabled: g.enabled,
    auto_click_relogin: g.auto_click_relogin,
    check_interval_seconds: g.check_interval_seconds,
    offline_confirmations: g.offline_confirmations ?? 2,
    recovery_confirmations: g.recovery_confirmations ?? 2,
    relogin_grace_seconds: g.relogin_grace_seconds ?? 90,
    relogin_cooldown_seconds: g.relogin_cooldown_seconds ?? 300,
    relogin_max_attempts: g.relogin_max_attempts ?? 2,
    stale_sync_minutes: g.stale_sync_minutes,
    notify_enabled: g.notify_enabled,
    notify_repeat_minutes: g.notify_repeat_minutes,
    recovery_notify_enabled: g.recovery_notify_enabled,
  }
}

function verifiedPolicy(data: DesktopState): DesktopState {
  if (
    typeof data.settings?.auto_login !== 'boolean' ||
    typeof data.settings?.nightly_restart !== 'boolean' ||
    typeof data.running !== 'boolean'
  )
    throw new Error('未能核对微信桌面计划')
  return data
}

function Badge({ tone, children }: { tone: Tone; children: ReactNode }) {
  return <span className={'ws-badge ws-' + tone}>{children}</span>
}

function Toggle({
  label,
  detail,
  on,
  disabled,
  change,
}: {
  label: string
  detail?: ReactNode
  on: boolean
  disabled?: boolean
  change: (on: boolean) => void
}) {
  return (
    <label className="ws-row">
      <span>
        <strong>{label}</strong>
        {detail && <small>{detail}</small>}
      </span>
      <input
        type="checkbox"
        role="switch"
        className="ws-toggle"
        aria-label={label}
        checked={on}
        disabled={disabled}
        onChange={(e) => change(e.target.checked)}
      />
    </label>
  )
}

function Amount({
  label,
  unit,
  value,
  min,
  max,
  disabled,
  change,
}: {
  label: string
  unit: string
  value: number
  min: number
  max: number
  disabled?: boolean
  change: (n: number) => void
}) {
  return (
    <label className="ws-amount">
      <span>{label}</span>
      <span className="ws-box">
        <input
          type="number"
          min={min}
          max={max}
          step={1}
          required
          aria-label={label}
          value={Number.isFinite(value) ? value : ''}
          disabled={disabled}
          onChange={(e) => change(e.target.valueAsNumber)}
        />
        <span>{unit}</span>
      </span>
    </label>
  )
}

function Footer({
  label,
  dirty,
  repair,
  hint,
  error,
  saved,
  busy,
  waiting,
  reset,
  save,
}: {
  label: string
  dirty: boolean
  hint: string
  error: string
  saved: boolean
  busy: boolean
  repair?: boolean
  waiting: boolean
  reset: () => void
  save: () => void
}) {
  return (
    <div className="ws-footer">
      <span role="status" className={error || hint ? 'ws-alert' : saved && !dirty ? 'ws-saved' : ''}>
        {error ||
          hint ||
          (dirty ? (
            '有未保存的修改'
          ) : repair ? (
            '夜间计划与配置不一致，请重新应用计划'
          ) : saved ? (
            <>
              <Check size={15} /> 设置已保存
            </>
          ) : (
            ''
          ))}
      </span>
      <div className="ws-actions">
        {dirty && (
          <button type="button" className="btn" disabled={busy} onClick={reset}>
            撤销修改
          </button>
        )}
        <button
          type="button"
          className="btn primary"
          onClick={save}
          disabled={busy || !!hint || (!dirty && !repair)}
        >
          {waiting && <LoaderCircle className="ws-spin" size={15} />}{' '}
          {waiting ? '正在保存' : repair && !dirty ? '重新应用计划' : label}
        </button>
      </div>
    </div>
  )
}

function Preferences() {
  const [choice, setPanel] = useState<'desktop' | 'guard' | undefined>(
    new URLSearchParams(location.hash.split('?')[1]).get('section') === 'guard' ? 'guard' : undefined,
  )
  const [stored, setStored] = useState<DesktopState>()
  const [draft, setDraft] = useState<Policy>()
  const [savedGuard, setSavedGuard] = useState<Guard>()
  const [guard, setGuard] = useState<Guard>()
  const [busy, setBusy] = useState<'load' | 'guard' | 'desktop' | 'check' | ''>('load')
  const [guardCheck, setGuardCheck] = useState('')
  const [checkError, setCheckError] = useState('')
  const [desktopError, setDesktopError] = useState('')
  const [guardError, setGuardError] = useState('')
  const [saved, setSaved] = useState('')
  const [reload, setReload] = useState(0)
  useEffect(() => {
    let active = true
    setBusy('load')
    setSaved('')
    const desktop = pageData<DesktopState>('/api/desktop-settings', reload > 0)
      .then(verifiedPolicy)
      .then((policy) => {
        if (!active) return
        setStored(policy)
        setDraft(policy.settings)
        setDesktopError('')
      })
      .catch((e) => {
        if (!active) return
        setStored(undefined)
        setDraft(undefined)
        setDesktopError(errorText(e))
      })
    const config = pageData<Config>('/api/status-lite', reload > 0)
      .then((data) => {
        if (!active) return
        const value = guardFields(data)
        setSavedGuard(value)
        setGuard(value)
        setGuardCheck(lastCheck(data.login_guard))
        setGuardError('')
        setCheckError('')
      })
      .catch((e) => {
        if (!active) return
        setSavedGuard(undefined)
        setGuard(undefined)
        setGuardError(errorText(e))
      })
    void Promise.all([desktop, config]).then(() => {
      if (active) setBusy('')
    })
    return () => {
      active = false
    }
  }, [reload])

  const desktopDirty = JSON.stringify(draft) !== JSON.stringify(stored?.settings)
  const guardDirty = JSON.stringify(guard) !== JSON.stringify(savedGuard)
  const guardBlocked = !stored
  const from = minutes(draft?.stop_time ?? '')
  const to = minutes(draft?.start_time ?? '')
  const gap = (to - from + 1440) % 1440
  const policyHint = !draft
    ? ''
    : !int(draft.delay_seconds, 1, 60)
      ? '启动后等待时间应为 1 到 60 秒'
      : !int(gap, 2, 720)
        ? '请选择有效时间，停止与启动需间隔 2 分钟至 12 小时'
        : ''
  const guardHint = !guard
    ? ''
    : !int(guard.check_interval_seconds, 15, 3600)
      ? '检查间隔应为 15 到 3600 秒'
      : !int(guard.stale_sync_minutes, 1, 1440) || !int(guard.notify_repeat_minutes, 1, 1440)
        ? '分钟数应在 1 到 1440 之间'
        : !int(guard.offline_confirmations, 2, 6) || !int(guard.recovery_confirmations, 1, 6)
          ? '掉线需 2 到 6 次，恢复需 1 到 6 次'
          : !int(guard.relogin_grace_seconds, 75, 900)
            ? '桌面登录宽限期应在 75 至 900 秒之间'
            : !int(guard.relogin_cooldown_seconds, 60, 86400) || !int(guard.relogin_max_attempts, 1, 5)
              ? '重试间隔应在 60 至 86400 秒，每次掉线最多尝试 1 到 5 次'
              : ''

  function changeDesktop(p: Partial<Policy>) {
    if (!draft || !stored) return
    const next = { ...draft, ...p }
    if (!next.auto_login && !int(next.delay_seconds, 1, 60))
      next.delay_seconds = stored.settings.delay_seconds
    if (p.nightly_restart === false && !int(gap, 2, 720)) {
      next.stop_time = stored.settings.stop_time
      next.start_time = stored.settings.start_time
    }
    setDraft(next)
    setDesktopError('')
    setSaved('')
  }
  function changeGuard(p: Partial<Guard>) {
    if (!guard || !savedGuard) return
    const next = { ...guard, ...p }
    if (!next.enabled) {
      if (!int(next.offline_confirmations, 2, 6))
        next.offline_confirmations = savedGuard.offline_confirmations
      if (!int(next.recovery_confirmations, 1, 6))
        next.recovery_confirmations = savedGuard.recovery_confirmations
      if (!int(next.relogin_grace_seconds, 75, 900))
        next.relogin_grace_seconds = savedGuard.relogin_grace_seconds
      if (!int(next.relogin_cooldown_seconds, 60, 86400))
        next.relogin_cooldown_seconds = savedGuard.relogin_cooldown_seconds
      if (!int(next.relogin_max_attempts, 1, 5)) next.relogin_max_attempts = savedGuard.relogin_max_attempts

      if (!int(next.check_interval_seconds, 15, 3600))
        next.check_interval_seconds = savedGuard.check_interval_seconds
      if (!int(next.stale_sync_minutes, 1, 1440)) next.stale_sync_minutes = savedGuard.stale_sync_minutes
    }
    if ((!next.enabled || !next.notify_enabled) && !int(next.notify_repeat_minutes, 1, 1440)) {
      next.notify_repeat_minutes = savedGuard.notify_repeat_minutes
    }
    setGuard(next)
    setGuardError('')
    setSaved('')
  }
  async function saveDesktop() {
    if (!draft || busy || policyHint || (!desktopDirty && stored?.running === draft.nightly_restart)) return
    setBusy('desktop')
    setDesktopError('')
    try {
      const result = verifiedPolicy(await api<DesktopState>('/api/desktop-settings', draft))
      setStored(result)
      setDraft(result.settings)
      setSaved('desktop')
    } catch (e) {
      setDesktopError(errorText(e))
    } finally {
      setBusy('')
    }
  }
  async function saveGuard() {
    if (!guard || busy || guardHint || !guardDirty) return
    setBusy('guard')
    setGuardError('')
    try {
      const data = await api<Config>('/api/config', {
        _save_source: 'login_guard',
        login_guard: { ...guard, notify_token_configured: true },
      })
      const current = guardFields(data)
      setGuard(current)
      setSavedGuard(current)
      setGuardCheck('')
      setCheckError('')
      setSaved('guard')
    } catch (e) {
      setGuardError(errorText(e))
    } finally {
      setBusy('')
    }
  }

  const checkBlocked = !savedGuard?.enabled || guardBlocked || guardDirty || desktopDirty || !!guardHint
  async function checkGuard() {
    if (!savedGuard || busy || checkBlocked) return
    if (
      !window.confirm(
        [
          '立即执行一次登录守护？',
          savedGuard.auto_click_relogin ? '检测到登录窗口时可能点击登录。' : '不会自动点击登录。',
          savedGuard.notify_enabled ? '可能按通知设置发送掉线或恢复提醒。' : '通知已关闭。',
          '本次按已保存的设置和提醒间隔执行。',
        ].join('\n'),
      )
    )
      return
    setBusy('check')
    setCheckError('')
    try {
      const [desktop, current] = await Promise.all([
        api<DesktopState>('/api/desktop-settings').then(verifiedPolicy),
        api<Config>('/api/status-lite').then(guardFields),
      ])
      if (
        desktop.running !== stored?.running ||
        JSON.stringify(desktop.settings) !== JSON.stringify(stored?.settings) ||
        JSON.stringify(current) !== JSON.stringify(savedGuard)
      )
        throw new Error('桌面计划或守护设置已改变，已取消检查。请刷新页面后核对。')
      const result = await api<{ state?: GuardStatus; skipped?: boolean; reason?: string }>(
        '/api/login-guard/run-once',
        { force_action: false, force_notify: false, confirm_action: true },
      )
      setGuardCheck(
        result.skipped
          ? result.reason === 'disabled'
            ? '守护已关闭，本次未执行'
            : '距上次检查过近或计划暂停，已跳过'
          : lastCheck(result.state),
      )
    } catch (e) {
      setCheckError(errorText(e))
    } finally {
      setBusy('')
    }
  }

  const panel =
    choice ??
    (busy !== 'load' && (!draft || (savedGuard?.enabled && !isOn(stored?.settings) && !stored?.running))
      ? 'guard'
      : 'desktop')
  return (
    <div className="ws-layout">
      {busy !== 'load' && (!draft || !guard) && (
        <div className="panel ws-banner" role="alert">
          <CircleAlert size={18} />
          <span>{!draft ? desktopError : guardError}。未确认当前状态前，无法开启另一套登录机制。</span>
          <button
            className="btn"
            disabled={desktopDirty || guardDirty || !!busy}
            onClick={() => setReload((r) => r + 1)}
          >
            重新读取
          </button>
        </div>
      )}
      <div className="ws-pick" role="group" aria-label="微信登录设置">
        <button type="button" aria-pressed={panel === 'desktop'} onClick={() => setPanel('desktop')}>
          <span>登录与重启</span>
          <small>
            {!draft
              ? busy === 'load'
                ? '核对中'
                : '不可用'
              : desktopDirty
                ? '未保存'
                : stored?.running || isOn(stored?.settings)
                  ? '已启用'
                  : '已关闭'}
          </small>
        </button>
        <button type="button" aria-pressed={panel === 'guard'} onClick={() => setPanel('guard')}>
          <span>掉线守护</span>
          <small>
            {!guard
              ? busy === 'load'
                ? '核对中'
                : '不可用'
              : guardDirty
                ? '未保存'
                : savedGuard?.enabled
                  ? '已启用'
                  : '已关闭'}
          </small>
        </button>
      </div>
      {busy === 'load' && (panel === 'desktop' ? !draft : !guard) && (
        <section className="panel ws-panel" aria-busy="true">
          <div className="ws-title">
            <LoaderCircle size={18} className="ws-spin" />
            <h3>{panel === 'desktop' ? '微信桌面' : '掉线守护'}</h3>
          </div>
          <p>
            {panel === 'desktop'
              ? '核对启动时自动登录和夜间自动重启计划…'
              : '核对持续检查登录状态和掉线提醒…'}
          </p>
        </section>
      )}
      {panel === 'desktop' && draft && stored && (
        <section className="panel ws-panel">
          <div className="ws-title">
            <span className="ws-icon">
              <Monitor size={20} />
            </span>
            <div>
              <h3>微信桌面</h3>
              <small>Selkies · {stored.timezone || '桌面时区'}</small>
            </div>
            {stored.running !== stored.settings.nightly_restart ? (
              <Badge tone="warning">计划状态不一致</Badge>
            ) : (
              <Badge tone={stored.running ? 'good' : 'quiet'}>
                {stored.running ? '夜间计划运行中' : '夜间计划已关闭'}
              </Badge>
            )}
          </div>
          <fieldset disabled={!!busy} className="ws-desktop-options">
            <div className="ws-option">
              <Toggle
                label="启动时自动登录"
                on={draft.auto_login}
                detail="下次定时启动微信或容器启动时尝试登录。若微信要求扫码或手机确认，仍需手动完成。"
                change={(auto_login) => changeDesktop({ auto_login })}
              />
              <Amount
                label="启动后等待"
                unit="秒"
                value={draft.delay_seconds}
                min={1}
                max={60}
                disabled={!draft.auto_login}
                change={(delay_seconds) => changeDesktop({ delay_seconds })}
              />
            </div>
            <div className="ws-option">
              <Toggle
                label="夜间自动重启微信"
                on={draft.nightly_restart}
                detail="按桌面时区每天停止并重新启动微信。期间微信离线，飞牛和容器保持运行。"
                change={(nightly_restart) => changeDesktop({ nightly_restart })}
              />
              <div className="ws-times">
                <label>
                  <Moon size={15} />
                  停止时间
                  <input
                    type="time"
                    className="input"
                    value={draft.stop_time}
                    disabled={!draft.nightly_restart}
                    onChange={(e) => changeDesktop({ stop_time: e.target.value })}
                  />
                </label>
                <label>
                  <Sunrise size={15} />
                  启动时间
                  <input
                    type="time"
                    className="input"
                    value={draft.start_time}
                    disabled={!draft.nightly_restart}
                    onChange={(e) => changeDesktop({ start_time: e.target.value })}
                  />
                </label>
              </div>
              {draft.nightly_restart && int(gap, 2, 720) && (
                <div className="ws-schedule">
                  <Clock3 size={16} />
                  <span>
                    每天离线 <b>{duration(gap)}</b>，{to < from ? '次日' : ''}
                    {draft.start_time} 重新启动。
                    {draft.auto_login ? '保存不会立即重启。' : '自动登录已关闭，启动后可能需要手动登录。'}
                  </span>
                </div>
              )}
            </div>
          </fieldset>
          <Footer
            label="保存桌面设置"
            dirty={desktopDirty}
            repair={stored.running !== stored.settings.nightly_restart}
            hint={policyHint}
            error={desktopError}
            saved={saved === 'desktop'}
            busy={!!busy}
            waiting={busy === 'desktop'}
            reset={() => changeDesktop(stored.settings)}
            save={saveDesktop}
          />
        </section>
      )}
      {panel === 'guard' && guard && savedGuard && (
        <section className="panel ws-panel">
          <div className="ws-title">
            <span className="ws-icon ws-neutral">
              <ShieldCheck size={20} />
            </span>
            <div>
              <h3>Agent 登录守护</h3>
              <small>持续检查微信窗口 · 与启动自动登录协同运行</small>
            </div>
            <Badge tone={savedGuard.enabled ? 'good' : 'quiet'}>
              {savedGuard.enabled ? '已启用' : '已关闭'}
            </Badge>
          </div>
          <fieldset disabled={!!busy}>
            <div className="ws-option">
              <Toggle
                label="持续检查登录状态"
                on={guard.enabled}
                disabled={guardBlocked && !guard.enabled}
                detail="连续检测到登录页才判定掉线。同步停滞仅作诊断，群里安静不会触发重登。"
                change={(enabled) => changeGuard({ enabled })}
              />
              <div className="ws-note">
                <Info size={16} />
                桌面启动时先由自动登录处理。守护等待启动宽限期结束，只在明确出现登录按钮时尝试重登。扫码和手机确认仍需你操作，计划停机期间暂停尝试。
              </div>
            </div>
            {guard.enabled && (
              <div className="ws-option">
                <div className="ws-numbers">
                  <Amount
                    label="检查间隔"
                    unit="秒"
                    min={15}
                    max={3600}
                    value={guard.check_interval_seconds}
                    change={(check_interval_seconds) => changeGuard({ check_interval_seconds })}
                  />
                  <Amount
                    label="同步停滞阈值"
                    unit="分钟"
                    min={1}
                    max={1440}
                    value={guard.stale_sync_minutes}
                    change={(stale_sync_minutes) => changeGuard({ stale_sync_minutes })}
                  />
                </div>
                <div className="ws-numbers">
                  <Amount
                    label="掉线确认"
                    unit="次"
                    min={2}
                    max={6}
                    value={guard.offline_confirmations}
                    change={(offline_confirmations) => changeGuard({ offline_confirmations })}
                  />
                  <Amount
                    label="恢复确认"
                    unit="次"
                    min={1}
                    max={6}
                    value={guard.recovery_confirmations}
                    change={(recovery_confirmations) => changeGuard({ recovery_confirmations })}
                  />
                </div>
                <Toggle
                  label="掉线后尝试重新登录"
                  on={guard.auto_click_relogin}
                  change={(auto_click_relogin) => changeGuard({ auto_click_relogin })}
                />
                {guard.auto_click_relogin && (
                  <div className="ws-numbers">
                    <Amount
                      label="桌面登录宽限期"
                      unit="秒"
                      min={75}
                      max={900}
                      value={guard.relogin_grace_seconds}
                      change={(relogin_grace_seconds) => changeGuard({ relogin_grace_seconds })}
                    />
                    <Amount
                      label="重试间隔"
                      unit="秒"
                      min={60}
                      max={86400}
                      value={guard.relogin_cooldown_seconds}
                      change={(relogin_cooldown_seconds) => changeGuard({ relogin_cooldown_seconds })}
                    />
                    <Amount
                      label="单次掉线上限"
                      unit="次"
                      min={1}
                      max={5}
                      value={guard.relogin_max_attempts}
                      change={(relogin_max_attempts) => changeGuard({ relogin_max_attempts })}
                    />
                  </div>
                )}
                <Toggle
                  label="发送掉线通知"
                  on={guard.notify_enabled}
                  change={(notify_enabled) => changeGuard({ notify_enabled })}
                />
                {guard.notify_enabled && (
                  <Amount
                    label="重复提醒间隔"
                    unit="分钟"
                    min={1}
                    max={1440}
                    value={guard.notify_repeat_minutes}
                    change={(notify_repeat_minutes) => changeGuard({ notify_repeat_minutes })}
                  />
                )}
                <Toggle
                  label="恢复在线时通知"
                  on={guard.recovery_notify_enabled}
                  change={(recovery_notify_enabled) => changeGuard({ recovery_notify_enabled })}
                />
              </div>
            )}
          </fieldset>
          <a className="ws-more" href="#notifications">
            站内记录与外部通知设置 <ArrowUpRight size={14} />
          </a>
          <div className="ws-maintenance">
            <div>
              <strong>立即检查登录状态</strong>
              <small role="status" className={checkError ? 'ws-warning-text' : ''}>
                {busy === 'check'
                  ? '正在核对并执行守护…'
                  : guardDirty || desktopDirty
                    ? '请先保存或撤销修改'
                    : !savedGuard.enabled
                      ? '启用并保存登录守护后可执行'
                      : guardBlocked
                        ? '请先核对桌面计划'
                        : checkError || guardCheck || '按已保存的守护设置执行'}
              </small>
            </div>
            <button className="btn" type="button" onClick={checkGuard} disabled={!!busy || checkBlocked}>
              <RefreshCw size={15} className={busy === 'check' ? 'ws-spin' : ''} />
              {busy === 'check' ? '检查中' : '检查一次'}
            </button>
          </div>
          <Footer
            label="保存守护设置"
            dirty={guardDirty}
            hint={guardHint}
            error={guardError}
            saved={saved === 'guard'}
            busy={!!busy}
            waiting={busy === 'guard'}
            reset={() => changeGuard(savedGuard)}
            save={saveGuard}
          />
        </section>
      )}
    </div>
  )
}

function health(service: Service, sync?: string): [Tone, string] {
  if (service.container?.available && !service.container.ok) return ['warning', '容器未就绪']
  if (service.id === 'wechat-memory-sync' && sync && archiveNotices[sync])
    return ['warning', archiveNotices[sync][0]]
  if (service.health?.stale) return ['warning', '状态过期']
  if (service.health?.ok !== true) return ['warning', '需要检查']
  return ['good', '运行正常']
}

function ServiceRow({ service, sync }: { service: Service; sync?: string }) {
  const [tone, label] = health(service, sync)
  const { container, health: probe } = service
  const wait = service.id === 'wechat-memory-sync' && sync && archiveNotices[sync]
  const containerText = !container?.available
    ? '状态未知'
    : container.ok
      ? '运行中'
      : container.status || '已停止'
  const measurement =
    typeof probe?.latency_ms === 'number'
      ? Math.round(probe.latency_ms) + ' ms'
      : typeof probe?.age_seconds === 'number'
        ? Math.round(probe.age_seconds) + ' 秒前更新'
        : '暂无数据'
  return (
    <details className="ws-service">
      <summary>
        <div>
          <strong>{service.name || service.id}</strong>
          <small>{service.id}</small>
        </div>
        <span className="ws-probe">{measurement}</span>
        <span className="ws-restarts">{container?.restart_count ?? '—'}</span>
        <Badge tone={tone}>{label}</Badge>
      </summary>
      <div className="ws-details">
        <span>容器 {containerText}</span>
        {service.port && <span>内部端口 {service.port}</span>}
        <span>{measurement}</span>
        <span>重启 {container?.restart_count ?? '—'} 次</span>
        {container?.image && <code>{container.image}</code>}
        {wait && <p>{wait[1]}已核验的桌面记录仍可在分群同步中补收。</p>}
        {!wait && tone === 'warning' && <p>请在飞牛检查此容器的状态和最近日志，然后重新检测。</p>}
      </div>
    </details>
  )
}

const syncLabels: Record<string, string> = {
  ok: '同步正常',
  error: '同步异常',
  stale: '同步延迟',
  unknown: '暂无同步状态',
}

// Send the displayed retention counts with the request so the confirmation
// reflects the operation even if a server changes its defaults.
const retention = [
  ['ingest_runs', '消息导入', 1000],
  ['ai_index_runs', '索引构建', 1000],
  ['ai_memory_extract_runs', '记忆提取', 300],
  ['agent_skill_runs', '技能运行', 500],
  ['reply_outbox', '回复发件箱', 300],
] as const

function RuntimeCleanup() {
  const [busy, setBusy] = useState(false)
  const [deleted, setDeleted] = useState<number[]>()
  const [error, setError] = useState('')
  async function clean() {
    if (
      busy ||
      !window.confirm(
        [
          '永久删除超过以下保留数量的旧记录？',
          ...retention.map(([, title, n]) => title + '保留最近 ' + n + ' 条'),
          '包含回复发件箱中的旧草稿和发送记录。此操作无法撤销。',
          '聊天消息、记忆内容和媒体文件会保留。',
        ].join('\n'),
      )
    )
      return
    setBusy(true)
    setError('')
    setDeleted(undefined)
    try {
      const data = await api<{ deleted?: Record<string, number>; dry_run?: boolean }>(
        '/api/maintenance/cleanup',
        { confirm_action: true, limits: Object.fromEntries(retention.map(([key, , count]) => [key, count])) },
      )
      const counts = retention.map(([key]) => data.deleted?.[key] ?? -1)
      if (data.dry_run || counts.some((n) => !Number.isSafeInteger(n) || n < 0))
        throw new Error('未能核对清理结果，请检查服务记录')
      setDeleted(counts)
    } catch (e) {
      setError(errorText(e))
    } finally {
      setBusy(false)
    }
  }
  return (
    <section className="panel ws-panel">
      <div className="ws-title">
        <span className="ws-icon ws-neutral">
          <Trash2 size={19} />
        </span>
        <div>
          <h3>清理运行记录</h3>
          <small>永久删除超过保留数量的旧记录，包括回复发件箱里的旧草稿和发送记录。</small>
        </div>
      </div>
      <div className="ws-retention">
        {retention.map(([key, title, count], index) => (
          <div key={key}>
            <strong>{title}</strong>
            <small>保留最近 {count} 条</small>
            {deleted && <small>已清理 {deleted[index]} 条</small>}
          </div>
        ))}
      </div>
      <div className="ws-maintenance">
        <div role="status">
          {error && <small className="ws-warning-text">{error}</small>}
          {deleted && <strong>共清理 {deleted.reduce((a, b) => a + b, 0)} 条记录</strong>}
          <small>保留聊天消息、记忆内容和媒体文件。</small>
        </div>
        <button className="btn" type="button" disabled={busy} onClick={clean}>
          {busy ? <LoaderCircle className="ws-spin" size={15} /> : <Trash2 size={15} />}
          {busy ? '清理中' : '清理旧记录'}
        </button>
      </div>
    </section>
  )
}

function Diagnostics() {
  const [reload, setReload] = useState(0)
  const [loading, setLoading] = useState(true)
  const [overview, setOverview] = useState<Overview>()
  const [control, setControl] = useState<Controller>()
  const [suite, setSuite] = useState<Suite>()
  const [errors, setErrors] = useState<string[]>([])
  const [checked, setChecked] = useState('')

  useEffect(() => {
    let active = true
    setLoading(true)
    setErrors([])
    function probe<T>(path: string, label: string, update: (value?: T) => void) {
      return api<T>(path)
        .then((data) => {
          if (active) update(data)
        })
        .catch((e) => {
          if (!active) return
          update(undefined)
          setErrors((old) => [...old, label + ' · ' + errorText(e)])
        })
    }
    void Promise.all([
      probe<Controller>('/api/controller/status', '微信控制器', setControl),
      probe<Suite>('/api/suite-status', '服务列表', setSuite),
      probe<Overview>('/v1/overview', '历史同步', setOverview),
    ]).then(() => {
      if (!active) return
      setChecked(new Date().toLocaleTimeString('zh-CN', { hour12: false }))
      setLoading(false)
    })
    return () => {
      active = false
    }
  }, [reload])

  const readingDesktop = loading && !control
  const readingArchive = loading && !overview
  const desktop = control?.controller
  const accessibility = desktop?.accessibility
  const backend = control?.backend === 'pelorus' ? 'Pelorus' : control?.backend === 'x11' ? 'X11' : '控制器'
  const ready = control?.ok && desktop?.available && !desktop.login_window
  const archive = overview?.archive
  const sync = archive?.sync_state || 'unknown'
  const services = suite?.services || []
  const healthy = services.filter((s) => health(s, sync)[0] === 'good').length
  const desktopText = !desktop?.available ? '窗口不可用' : desktop.login_window ? '等待登录' : '已识别窗口'
  const details = [
    desktop?.window?.width && desktop.window.height
      ? desktop.window.width + ' × ' + desktop.window.height
      : '',
    typeof control?.latency_ms === 'number' ? Math.round(control.latency_ms) + ' ms' : '',
  ]
    .filter(Boolean)
    .join(' · ')
  return (
    <div className="ws-layout" aria-busy={loading}>
      <div className="ws-toolbar">
        <small>
          {overview?.version && 'Rust v' + overview.version + ' · '}
          {loading ? '正在检查服务…' : '上次检测 ' + checked}
        </small>
        <button className="btn" disabled={loading} onClick={() => setReload((n) => n + 1)}>
          <RefreshCw size={15} className={loading ? 'ws-spin' : ''} /> {loading ? '检测中' : '重新检测'}
        </button>
      </div>
      {errors.length > 0 && (
        <div className="panel ws-banner" role="alert">
          <CircleAlert size={18} />
          <div>
            {errors.map((e) => (
              <div key={e}>{e}</div>
            ))}
          </div>
        </div>
      )}
      <div className="ws-columns">
        <section className="panel ws-panel">
          <div className="ws-title">
            <span className="ws-icon">
              <Monitor size={20} />
            </span>
            <div>
              <h3>微信桌面</h3>
              <small>{[backend, details].filter(Boolean).join(' · ')}</small>
            </div>
            <Badge tone={readingDesktop ? 'quiet' : ready ? 'good' : 'warning'}>
              {readingDesktop ? '检测中' : desktopText}
            </Badge>
          </div>
          {ready ? (
            <div className="ws-checks">
              {(
                [
                  ['控件树', accessibility?.available],
                  ['搜索框', accessibility?.search],
                  ['输入框', accessibility?.input],
                ] as const
              ).map(([title, ok]) => (
                <span key={title} className={ok ? 'ws-saved' : ''}>
                  {ok ? <Check size={15} /> : <CircleAlert size={14} />}
                  {title}
                  {!ok && '未识别'}
                </span>
              ))}
            </div>
          ) : (
            <p>
              {readingDesktop
                ? '正在只读检查控制器…'
                : desktop?.login_window
                  ? '请在微信桌面完成扫码或手机确认。'
                  : '请检查微信是否已启动，窗口是否可见。'}
            </p>
          )}
          {desktop?.fallback_reason && <small>{desktop.fallback_reason}</small>}
          <a className="ws-more" href={desktopLink} target="_blank" rel="noreferrer">
            打开微信桌面 <ArrowUpRight size={14} />
          </a>
        </section>
        <section className="panel ws-panel">
          <div className="ws-title">
            <span className="ws-icon">
              <Database size={20} />
            </span>
            <div>
              <h3>微信历史库</h3>
              <small>
                {archive?.sync_time ? '上次同步 ' + timeLabel(archive.sync_time) : '历史消息与记忆索引'}
              </small>
            </div>
            <Badge tone={readingArchive || sync === 'unknown' ? 'quiet' : sync === 'ok' ? 'good' : 'warning'}>
              {readingArchive ? '检测中' : archiveNotices[sync]?.[0] || syncLabels[sync] || '状态未知'}
            </Badge>
          </div>
          <p>
            {readingArchive
              ? '正在检查历史同步…'
              : archiveNotices[sync]
                ? archiveNotices[sync][1] + '分群同步仍可使用已核验的桌面记录。'
                : archive?.ready
                  ? '归档中有 ' +
                    (archive.chats ?? 0).toLocaleString('zh-CN') +
                    ' 个会话，共 ' +
                    (archive.messages ?? 0).toLocaleString('zh-CN') +
                    ' 条消息。'
                  : '归档暂不可用，请在下方检查聊天同步与记忆库。'}
          </p>
          <a className="ws-more" href="#history-sync">
            查看分群同步和补收进度 <ArrowUpRight size={14} />
          </a>
        </section>
      </div>
      <details className="ws-disclosure">
        <summary>
          <Server size={16} /> 服务与容器
          {!!services.length && (
            <Badge tone={healthy === services.length ? 'good' : 'warning'}>
              {healthy} / {services.length} 正常
            </Badge>
          )}
        </summary>
        <div className="panel ws-panel">
          {services.length ? (
            <>
              <div className="ws-heading">
                <span>服务</span>
                <span>响应或更新</span>
                <span>重启次数</span>
                <span>状态</span>
              </div>
              {services.map((s) => (
                <ServiceRow key={s.id} service={s} sync={sync} />
              ))}
            </>
          ) : (
            <p>{loading ? '正在获取容器状态…' : '未获取到服务列表，请重新检测。'}</p>
          )}
        </div>
      </details>
      <details className="ws-disclosure">
        <summary>清理运行记录</summary>
        <RuntimeCleanup />
      </details>
    </div>
  )
}

export function Settings({ page }: { page: 'settings' | 'services' }) {
  return page === 'services' ? <Diagnostics /> : <Preferences />
}
