// Short-lived, per-tab reads for navigation only. Never cache messages, media,
// live state, guard checks or any action/validation request. A manual refresh
// always bypasses this cache. Cloning keeps input drafts out of other pages.
type PageResource = '/api/status-lite' | '/api/chats' | '/api/desktop-settings' | '/api/skills' | '/v1/models'
type PageEntry = { expires: number; request: Promise<unknown> }
const pages = new Map<PageResource, PageEntry>()
export async function pageData<T = any>(path: PageResource, fresh = false): Promise<T> {
  let entry = pages.get(path)
  if (fresh || !entry || entry.expires <= Date.now()) {
    const request = api(path)
    entry = { request, expires: Infinity }
    pages.set(path, entry)
    const item = entry
    request.then(
      () => {
        item.expires = Date.now() + 15000
        window.setTimeout(() => {
          if (pages.get(path) === item) pages.delete(path)
        }, 15000)
      },
      () => {
        if (pages.get(path) === item) pages.delete(path)
      },
    )
  }
  const value = await entry.request
  // An intervening write or explicit refresh superseded this read.
  if (pages.get(path) !== entry) return pageData(path)
  return structuredClone(value) as T
}

export async function api<T = any>(url: string, body?: unknown): Promise<T> {
  if (body === undefined) return request<T>(url)
  pages.clear()
  try {
    return await request<T>(url, body)
  } finally {
    pages.clear()
  }
}
async function request<T>(url: string, body?: unknown): Promise<T> {
  const res = await fetch(url, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    cache: 'no-store',
    signal: AbortSignal.timeout(
      /(generate|simulate|diagnostics|test-|preview-reply|reply\/(draft|send)|rebuild|reports|extract-memory|skills\/(test|run)|photos\/retry)/.test(
        url,
      )
        ? 180000
        : 35000,
    ),
  })
  const data = await res.json().catch(() => ({ ok: false, error: '服务暂时不可用，请稍后刷新' }))
  if (!res.ok || (data.ok === false && !url.startsWith('/api/suite-status')))
    throw Object.assign(new Error(data.error || data.message || '请求失败，请核对服务状态'), {
      rejected: res.status === 422 && !data.uncertain,
    })
  return data as T
}
export type Session = {
  name: string
  time: string
  preview: string
  selected: boolean
  duplicate: boolean
  unread: number | null
}
export type Message = { quoted_target?: string; text: string; sender: string; kind: string; time: string; own: boolean | null }
export type Live = {
  logged_in: boolean
  signed_out?: boolean
  focused: boolean
  verified: boolean
  draft: boolean
  group: boolean
  members: number | null
  active: string
  editable: boolean
  revision: string
  sessions: Session[]
  messages: Message[]
  window_id: number
  popup: boolean
  searching: boolean
}
export type Notify = (s: string, bad?: boolean) => void
export const desktopLink = import.meta.env?.VITE_WECHAT_URL || 'https://' + location.hostname + ':3001/'
// Keep unfinished text in this tab only. A recovered message is never pasted
// into the real desktop until a separate, explicit confirmation.
type SavedDraft = { body: string; needsNativeQuote?: boolean }
export function savedDrafts(): Record<string, SavedDraft> {
  try {
    return JSON.parse(sessionStorage.getItem('workspace:drafts') || '{}') || {}
  } catch {
    return {}
  }
}
export function retainDrafts(d: Record<string, SavedDraft>) {
  try {
    sessionStorage.setItem(
      'workspace:drafts',
      JSON.stringify(
        Object.fromEntries(
          Object.entries(d)
            .filter(([, v]) => v.body)
            // Never retain another member's message in browser storage. A
            // restored reply must be re-bound before it can leave the editor.
            .map(([k, v]) => [k, { body: v.body, needsNativeQuote: v.needsNativeQuote || undefined }]),
        ),
      ),
    )
    return true
  } catch {
    return false
  }
}
export async function restoreDraft(chat: string, body: string) {
  const live = await api<Live>('/v1/live')
  if (!live.verified || !live.group || live.active !== chat)
    throw new Error('请先在消息中心打开原群「' + chat + '」')
  const d = savedDrafts()
  if (Object.hasOwn(d, chat) && d[chat].body) throw new Error('原群有未完成的草稿，请先处理')
  if (!retainDrafts({ ...d, [chat]: { body } })) throw new Error('本机未允许暂存草稿，请复制内容')
  location.hash = 'inbox'
}
export function timeLabel(s: string) {
  return s
    ? new Date(s).toLocaleString('zh-CN', {
        month: '2-digit',
        day: '2-digit',
        hour: '2-digit',
        minute: '2-digit',
        hour12: false,
        timeZone: 'Asia/Shanghai',
      })
    : '—'
}
