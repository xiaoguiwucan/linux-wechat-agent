import { useState, useEffect, useRef, type ReactNode } from 'react'
import { Activity, History, ImagePlus, ShieldCheck } from 'lucide-react'
import { api, timeLabel, type Notify, desktopLink } from './api'
import './recovery.css'

type Guard = {
  phase: string
  enabled: boolean
  reason: string
  last_checked_at: string
  last_online_at: string
  check_interval_seconds: number
  offline_confirmations: number
  recovery_confirmations: number
  offline_streak: number
  online_streak: number
  auto_click_relogin: boolean
  action_count: number
  relogin_max_attempts: number
  action_cooldown_remaining: number
  sync_stale: boolean
  incident_active: boolean
  notify_enabled: boolean
  effective_channel: string
  last_notify_result?: { ok: boolean; reason: string }
}
type Report = {
  chat: string
  phase: string
  enabled: boolean
  running: boolean
  recovered: number
  pending: number
  mentions: number
  last_scan_at: string
  last_online_at: string
  cursor_at: string
  last_received_at: string
  last_confirmed_at: string
  last_error: string
}
type Item = {
  seq: number
  sender: string
  kind: string
  status: string
  time: string
  text: string
  source: string
  mention: boolean
}
type Photo = {
  token: string
  captured: boolean
  sender: string
  index: number
  previous: string
  next: string
  time: string
  suggested_timestamp?: number
}
type Candidates = { chat_display_name: string; members: string[]; items: Photo[] }
const failure = (e: unknown) => (e instanceof Error ? e.message : '数据不可用，请稍后重试')
const qs = (name: string) => '?chat=' + encodeURIComponent(name)
export const phaseName: Record<string, string> = {
  online: '在线',
  disabled: '已停用',
  unknown: '待核实',
  suspected_logout: '疑似掉线',
  offline: '离线',
  qr_required: '需扫码',
  waiting_mobile_confirm: '需手机确认',
  recovering: '核实恢复中',
  scanning: '补收中',
  queued: '等待桌面空闲',
  hidden: '等待群会话可见',
  idle: '监听中',
}

// Poll only while visible. Bind every response to the selected group and
// discard old status on a failed read so a stale green badge cannot linger.
export function useRecovery(chat: string, active: boolean) {
  const [info, setInfo] = useState<{ chat: string; r?: Report; g?: Guard; err?: string; now: number }>()
  const [version, reload] = useState(0)
  useEffect(() => {
    if (!chat || !active) return
    let valid = true,
      waiting = false
    const refresh = async () => {
      if (document.hidden || waiting) return
      waiting = true
      try {
        const [r, g] = await Promise.allSettled([
          api<Report>('/v1/recovery' + qs(chat)),
          api<{ login_guard: Guard }>('/api/login-guard/state'),
        ])
        if (!valid) return
        const value = r.status === 'fulfilled' && r.value.chat === chat ? r.value : undefined
        setInfo({
          chat,
          r: value,
          g: g.status === 'fulfilled' ? g.value.login_guard : undefined,
          now: Date.now(),
          err:
            r.status === 'rejected'
              ? failure(r.reason)
              : g.status === 'rejected'
                ? failure(g.reason)
                : !value
                  ? '本群补收状态不可用'
                  : '',
        })
      } finally {
        waiting = false
      }
    }
    void refresh()
    const timer = window.setInterval(refresh, 5000)
    document.addEventListener('visibilitychange', refresh)
    return () => {
      valid = false
      window.clearInterval(timer)
      document.removeEventListener('visibilitychange', refresh)
    }
  }, [chat, active, version])
  const valid = info?.chat === chat ? info : undefined
  const g = valid?.g,
    r = valid?.r
  const late = !!(
    g?.enabled &&
    g.last_checked_at &&
    valid &&
    valid.now - Date.parse(g.last_checked_at) > Math.max(g.check_interval_seconds * 2, 45) * 1000
  )
  const alert = !!(g?.incident_active || g?.phase === 'suspected_logout' || late || r?.phase === 'offline')
  return { g, r, alert, late, err: valid?.err, refresh: () => reload((x) => x + 1) }
}
const inputDate = (t?: number) => (t ? new Date((t + 8 * 3600) * 1000).toISOString().slice(0, 16) : '')
function Pictures({
  chat,
  notify,
  refresh,
  disabled,
}: {
  chat: string
  notify: Notify
  refresh: () => void
  disabled: boolean
}) {
  const [data, set] = useState<Candidates>()
  const [id, select] = useState('')
  const [sender, choose] = useState('')
  const [date, time] = useState('')
  const [busy, lock] = useState(false)
  const [err, error] = useState('')
  const found = data?.items.find((x) => x.token === id)
  const stamp = Date.parse(date + ':00+08:00') / 1000
  function pick(t: string) {
    select(t)
    const row = data?.items.find((x) => x.token === t)
    choose('')
    time(inputDate(row?.suggested_timestamp))
  }
  async function read() {
    lock(true)
    error('')
    set(undefined)
    pick('')
    try {
      const res = await api<Candidates>('/api/photos/history' + qs(chat))
      if (res.chat_display_name !== chat) throw new Error('群名已变化，请重新打开目标群')
      set(res)
    } catch (e) {
      error(failure(e))
    } finally {
      lock(false)
    }
  }
  async function save() {
    if (!found || found.captured || !sender || !Number.isFinite(stamp) || busy || disabled) return
    if (
      !window.confirm(
        '确认「' +
          chat +
          '」中这张图片由「' +
          sender +
          '」在北京时间 ' +
          date.replace('T', ' ') +
          ' 发出？将读取微信原图并按本群视觉设置处理，不向群内发言。',
      )
    )
      return
    lock(true)
    error('')
    try {
      const res = await api<{ duplicate: boolean; analysis_status: string }>('/api/photos/history/confirm', {
        chat,
        token: id,
        sender,
        confirmed: true,
        timestamp: stamp,
      })
      set(undefined)
      pick('')
      refresh()
      notify(
        res.duplicate
          ? '原图已经入库，未重复导入'
          : res.analysis_status === 'pending'
            ? '原图已补收，正在识别'
            : '原图已补收，请在照片库核对',
      )
    } catch (e) {
      error(failure(e))
      set(undefined)
      pick('')
    } finally {
      lock(false)
    }
  }
  return (
    <details className="rc-box">
      <summary>
        <ImagePlus size={16} /> 核对历史图片
      </summary>
      <small>
        在微信桌面打开本群，核对原生聊天记录中的作者与时间，再回到聊天窗口，保持原图消息可见。仅列出可核验的图片，昵称重复或归属不明时请勿导入。
      </small>
      <button type="button" className="btn" disabled={busy || disabled} onClick={read}>
        {busy ? '处理中…' : '读取当前群可见图片'}
      </button>
      {err && (
        <p className="dx-error" role="alert">
          {err}
        </p>
      )}
      {data &&
        (data.items.length ? (
          <div className="rc-pick">
            <label>
              图片及相邻消息
              <select
                aria-label="待核对的图片"
                value={id}
                onChange={(e) => pick(e.target.value)}
                disabled={busy}
              >
                <option value="">请选择已核对的图片</option>
                {data.items.map((x) => (
                  <option key={x.token} value={x.token} disabled={x.captured}>
                    {x.captured ? '已入库 · ' : ''}第 {x.index + 1} 条 · {x.time || '时间待核实'} ·{' '}
                    {x.next ? '下一条 ' + x.next : '上一条 ' + x.previous}
                  </option>
                ))}
              </select>
            </label>
            <label>
              发送人
              <select
                aria-label="图片发送人"
                value={sender}
                onChange={(e) => choose(e.target.value)}
                disabled={!found || busy}
              >
                <option value="">核实后选择</option>
                {data.members.map((m) => (
                  <option key={m}>{m}</option>
                ))}
              </select>
            </label>
            <label>
              发送时间（北京）
              <input
                className="input"
                type="datetime-local"
                value={date}
                onChange={(e) => time(e.target.value)}
                disabled={!found || busy}
              />
            </label>
            <button
              className="btn"
              type="button"
              onClick={save}
              disabled={
                disabled || busy || !found || !sender || !Number.isFinite(stamp) || stamp > Date.now() / 1000
              }
            >
              确认并补收原图
            </button>
          </div>
        ) : (
          <small>当前没有可核验的图片</small>
        ))}
    </details>
  )
}

type Props = {
  chat: string
  notify: Notify
  locked: boolean
  state: ReturnType<typeof useRecovery>
  children: ReactNode
  photos: boolean
}
export function Recovery({ chat, notify, locked, state, children, photos }: Props) {
  const { g, r, late, err, refresh } = state
  const [items, setItems] = useState<Item[]>([])
  const [error, setError] = useState('')
  const [busy, wait] = useState(false)
  const [tick, bump] = useState(0)
  const [before, page] = useState<number[]>([])
  const cursor = before.at(-1) || 0
  const requested = useRef(false)
  const [exhausted, end] = useState(true)
  useEffect(() => {
    let valid = true
    setError('')
    api<{ items: Item[] }>(
      '/v1/recovery-history' + qs(chat) + '&limit=11' + (cursor ? '&before_seq=' + cursor : ''),
    )
      .then((v) => {
        if (valid) {
          setItems(v.items.slice(0, 10))
          end(v.items.length <= 10)
        }
      })
      .catch((e) => {
        if (valid) {
          setItems([])
          setError(failure(e))
        }
      })
    return () => {
      valid = false
    }
  }, [chat, cursor, r?.last_scan_at, r?.recovered, r?.pending, tick])
  async function scan() {
    if (requested.current || locked || !r?.enabled || r.running) return
    requested.current = true
    wait(true)
    try {
      await api('/v1/recovery', { chat })
      notify('已提交「' + chat + '」补收检查，不发送历史回复')
      page([])
      refresh()
      bump((v) => v + 1)
    } catch (e) {
      notify(failure(e), true)
    } finally {
      wait(false)
      requested.current = false
    }
  }
  return (
    <>
      {err && (
        <p role="alert" className="dx-error">
          {err}
        </p>
      )}
      <div className="dx-columns">
        <div>
          <h3>
            <ShieldCheck size={18} /> 微信连接{' '}
            <button onClick={() => (location.hash = 'settings?section=guard')}>守护设置 ↗</button>
          </h3>
          <div className="rc-status" data-alert={state.alert}>
            <strong>{late ? '守护检查超时' : g ? phaseName[g.phase] || '待确认' : '等待守护数据'}</strong>
            <span>{g?.reason}</span>
          </div>
          <dl className="rc-list">
            <dt>守护检查</dt>
            <dd>
              {g?.enabled ? timeLabel(g.last_checked_at) + ' · 每 ' + g.check_interval_seconds + ' 秒' : '—'}
            </dd>
            <dt>连续采样</dt>
            <dd>{g?.enabled ? '掉线 ' + g.offline_streak + ' 次 · 在线 ' + g.online_streak + ' 次' : '—'}</dd>
            <dt>自动重登</dt>
            <dd>
              {g?.enabled && !g.auto_click_relogin
                ? '未开启'
                : g?.enabled
                  ? g.action_count +
                    ' / ' +
                    g.relogin_max_attempts +
                    ' 次' +
                    (g.action_cooldown_remaining ? ' · 冷却 ' + g.action_cooldown_remaining + ' 秒' : '')
                  : '—'}
            </dd>
            <dt>掉线通知</dt>
            <dd>
              <a href="#notifications">
                {!g?.notify_enabled
                  ? '未启用'
                  : g.effective_channel === 'local'
                    ? '仅站内'
                    : g.effective_channel === 'generic_webhook'
                      ? 'Webhook'
                      : 'Clawbot'}
                {g?.last_notify_result?.ok === false ? ' · 需检查' : ''} ↗
              </a>
            </dd>
            <dt>最近实时收信</dt>
            <dd>{timeLabel(r?.last_received_at || '')}</dd>
            <dt>最近确认送达</dt>
            <dd>{timeLabel(r?.last_confirmed_at || '')}</dd>
          </dl>
          {g?.sync_stale && (
            <small>消息同步已超过设置的间隔。请核对归档源，群内暂无新消息也可能出现此提示。</small>
          )}
          <div className="dx-links">
            <a target="_blank" rel="noopener" href={desktopLink}>
              打开微信桌面 ↗
            </a>{' '}
            <a href="#notifications">提醒记录 ↗</a>
          </div>
        </div>
        <div>
          <h3>
            <Activity size={18} /> 本群补收{' '}
            <button disabled={locked || busy || !r?.enabled || r.running} onClick={scan}>
              {busy || r?.running ? '已排队或补收中' : '立即补收'}
            </button>
          </h3>
          {children}
          <div className="rc-stats">
            <span>
              <b>{r?.recovered ?? '—'}</b>已补收
            </span>
            <span>
              <b>{r?.pending ?? '—'}</b>待核对
            </span>
            <span>
              <b>{r?.mentions ?? '—'}</b>历史提及
            </span>
          </div>
          <small>
            {r ? phaseName[r.phase] || '状态待核实' : '正在核对'} · 最近扫描{' '}
            {timeLabel(r?.last_scan_at || '')} · 进度 {timeLabel(r?.cursor_at || '')}
          </small>
          <small>
            仅检查可见记录和可用归档。实时 @
            本人仍必回，历史消息只补收，不补发。桌面忙时等待，群会话不可见时请在微信中打开。
          </small>
          {r?.last_error && (
            <p className="dx-error" role="alert">
              {r.last_error}
            </p>
          )}
        </div>
      </div>
      {photos && (
        <Pictures
          chat={chat}
          notify={notify}
          disabled={locked || !r?.enabled || busy || !!r.running}
          refresh={() => {
            refresh()
            bump((v) => v + 1)
          }}
        />
      )}
      <details className="rc-box" open>
        <summary>
          <History size={16} /> 补收明细 · 北京时间
        </summary>
        {error ? (
          <p className="dx-error">{error}</p>
        ) : !items.length ? (
          <small>暂无记录。微信未同步到这台设备的内容无法从这里恢复。</small>
        ) : (
          items.map((x) => (
            <div className="rc-item" key={x.seq}>
              <small>
                {timeLabel(x.time)} · {x.source === 'archive' ? '归档' : '微信'}
              </small>
              <strong>{x.sender || '作者待核实'}</strong>
              <span>
                {x.mention ? '历史提及 · ' : ''}
                {x.kind === 'image' ? '[图片]' : x.text}
              </span>
              <b>{x.status === 'recovered' ? '已补收' : '待核对'}</b>
            </div>
          ))
        )}
        {(cursor > 0 || !exhausted) && (
          <div className="dx-links">
            <button disabled={!cursor} onClick={() => page(before.slice(0, -1))}>
              上一页
            </button>
            第 {before.length + 1} 页
            <button
              disabled={exhausted || !items.length}
              onClick={() => page([...before, items[items.length - 1].seq])}
            >
              下一页
            </button>
          </div>
        )}
      </details>
    </>
  )
}
