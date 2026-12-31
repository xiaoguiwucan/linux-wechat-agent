import { useEffect, useRef, useState } from 'react'
import { FileJson, ShieldCheck, X } from 'lucide-react'
import { api } from './api'
import { chunkImportMessages, readFile, type ImportPreview } from './historyImport'

export type SyncSettings = {
  enabled: boolean
  mode: 'auto' | 'desktop' | 'archive'
  interval_seconds: number
  lookback_days: number
  batch_size: number
  memory_enabled: boolean
}
export const modes = { auto: '合并核对', desktop: '仅微信桌面', archive: '仅历史库与导入' }
const help = {
  auto: '合并微信桌面、已打开的本群「聊天记录」窗口、断线补收、历史库和导入记录。历史库暂不可用时仍可核对桌面记录。',
  desktop: '核对微信桌面、已打开的本群「聊天记录」窗口和断线补收记录，范围受客户端已加载内容限制。',
  archive: '只使用历史库和已导入的记录。此项不会改变实时接话设置。',
}
const numbers = [
  ['interval_seconds', '同步间隔', '秒', 15, 3600],
  ['lookback_days', '回看范围', '天', 1, 365],
  ['batch_size', '每批上限', '条', 20, 2000],
] as const
const beijing = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai',
  year: 'numeric',
  month: '2-digit',
  day: '2-digit',
  hourCycle: 'h23',
  hour: '2-digit',
  minute: '2-digit',
})
const fmtTime = (at: number) => (at > 0 ? beijing.format(at * 1000) : '—')

type Props = {
  panel: 'settings' | 'import'
  chat: string
  settings: SyncSettings
  close: (message?: string) => void
}
export function SyncDialog({ panel, chat, settings, close }: Props) {
  const dialog = useRef<HTMLDialogElement>(null)
  const [draft, edit] = useState(settings)
  const [file, select] = useState<ImportPreview>()
  const [reading, setReading] = useState(false)
  const [busy, wait] = useState(false)
  const [error, showError] = useState('')
  const [progress, setProgress] = useState<{
    done: number
    total: number
    added: number
    duplicates: number
    failedAt?: number
  }>()
  const requested = useRef(false)
  const cancelled = useRef(false)
  const importing = panel === 'import'
  const allowed = settings.enabled && settings.mode !== 'desktop'
  const ready = importing
    ? !!file && !reading && allowed
    : JSON.stringify(draft) !== JSON.stringify(settings) &&
      numbers.every(([k, , , min, max]) => Number.isInteger(draft[k]) && draft[k] >= min && draft[k] <= max)
  useEffect(() => {
    const view = dialog.current!
    view.showModal()
    return () => view.close()
  }, [])
  async function choose(input: HTMLInputElement) {
    const next = input.files?.[0]
    select(undefined)
    setProgress(undefined)
    showError('')
    if (!next) return
    setReading(true)
    try {
      select(await readFile(next, chat))
    } catch (err) {
      showError(err instanceof Error ? err.message : '文件读取失败。')
      input.value = ''
    } finally {
      setReading(false)
    }
  }
  async function runImport(startBatch = 0) {
    if (requested.current || !file || !allowed || !chat) return
    const chunks = chunkImportMessages(file.messages, chat)
    requested.current = true
    cancelled.current = false
    wait(true)
    showError('')
    let added = startBatch > 0 ? (progress?.added ?? 0) : 0
    let duplicates = startBatch > 0 ? (progress?.duplicates ?? 0) : 0
    try {
      for (let i = startBatch; i < chunks.length; i++) {
        if (cancelled.current) {
          setProgress({ done: i, total: chunks.length, added, duplicates, failedAt: i })
          showError(`已暂停在第 ${i + 1} / ${chunks.length} 批，已导入 ${added} 条，可继续上传剩余批次。`)
          return
        }
        setProgress({ done: i, total: chunks.length, added, duplicates })
        try {
          const result = await api<{ added: number; duplicates: number }>('/v1/history-sync', {
            action: 'import',
            chat,
            messages: chunks[i],
          })
          added += result.added
          duplicates += result.duplicates
          setProgress({ done: i + 1, total: chunks.length, added, duplicates })
        } catch (err) {
          setProgress({ done: i, total: chunks.length, added, duplicates, failedAt: i })
          const detail = err instanceof Error ? err.message : '提交失败'
          showError(`第 ${i + 1} / ${chunks.length} 批失败：${detail}。可点击“继续导入”从失败批次重试。`)
          return
        }
      }
      if (!dialog.current?.open) return
      close(
        '「' +
          chat +
          '」导入 ' +
          added +
          ' 条，重复 ' +
          duplicates +
          ' 条（共 ' +
          chunks.length +
          ' 批）。历史消息不会触发回复。',
      )
    } finally {
      requested.current = false
      wait(false)
    }
  }
  async function submit() {
    if (importing) {
      await runImport(0)
      return
    }
    if (requested.current || !ready || !chat) return
    requested.current = true
    wait(true)
    showError('')
    try {
      await api('/v1/history-sync', { action: 'save', chat, settings: draft })
      if (!dialog.current?.open) return
      close('已保存「' + chat + '」的同步设置')
    } catch (err) {
      showError(err instanceof Error ? err.message : '提交失败，请刷新进度后核对。')
    } finally {
      requested.current = false
      wait(false)
    }
  }

  return (
    <dialog
      ref={dialog}
      className="hs-dialog"
      aria-labelledby="hs-heading"
      onCancel={(e) => {
        e.preventDefault()
        if (!requested.current) close()
      }}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault()
          void submit()
        }}
      >
        <header>
          <div>
            <h2 id="hs-heading">{importing ? '导入历史消息' : '分群同步设置'}</h2>
            <strong>{chat}</strong>
          </div>
          <button className="iconbtn" type="button" disabled={busy} aria-label="关闭" onClick={() => close()}>
            <X size={18} />
          </button>
        </header>
        <fieldset disabled={busy && !importing} className="hs-editor">
          {importing ? (
            <>
              <label className="hs-upload">
                <b>
                  <FileJson size={16} /> 选择已获授权的明文聊天记录
                </b>
                <small>
                  支持工作台 JSON、ChatLab 0.0.2 单群 JSON、JSONL、CSV 和微信 TXT。UTF-8 编码，本地解析后自动按每批最多
                  500 条分段上传（单文件上限 20 MiB / 50,000 条）。请勿上传数据库、口令或密钥。
                </small>
                <input
                  type="file"
                  aria-label="选择聊天记录"
                  accept=".json,.jsonl,.ndjson,.csv,.txt,application/json,text/csv,text/plain"
                  disabled={reading || busy || !allowed}
                  onChange={(e) => void choose(e.currentTarget)}
                />
              </label>
              <details>
                <summary>查看导入格式</summary>
                <pre>
                  {JSON.stringify(
                    {
                      chat,
                      messages: [{ id: '原消息唯一编号', at: 1700000000, sender: '发言人', text: '消息内容' }],
                    },
                    null,
                    2,
                  )}
                </pre>
                <p>
                  JSON/ChatLab 群名须完全一致；CSV 支持中英文表头（时间、发言人、内容，可选群名/类型/ID）；TXT
                  支持常见北京时间导出格式；JSONL 每行一条 JSON 对象。kind 默认 text。
                </p>
              </details>
              <p>
                所有文件均在浏览器本地转换，自动保留引用上下文与链接/文件标题；有 ownerId
                时排除本人。分段上传幂等去重，中途暂停或失败后可从当前批次继续。
              </p>
              {reading && <p role="status">正在本机解析文件…</p>}
              {file && (
                <div role="status" className="hs-preview">
                  <strong>
                    将向「{chat}」导入 {file.messages.length} 条记录
                    {file.duplicates > 0 && '，文件内重复 ' + file.duplicates + ' 条'}
                  </strong>
                  <p>
                    格式：{file.formatLabel} · 预计 {file.batches} 批 · 时间范围 {fmtTime(file.earliest)} 至{' '}
                    {fmtTime(file.latest)}
                    {file.skipped > 0 && ' · 跳过 ' + file.skipped + ' 条'}
                  </p>
                  {file.note && <p>{file.note}</p>}
                  {file.sample.length > 0 && (
                    <ul style={{ margin: '6px 0 0', paddingLeft: '18px', fontSize: '0.85em' }}>
                      {file.sample.map((row) => (
                        <li key={row.id}>
                          [{fmtTime(row.at)}] {row.sender}：{Array.from(row.text).slice(0, 60).join('')}
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              )}
              {progress && (
                <div role="status" className="hs-preview">
                  <p>
                    {busy
                      ? `正在导入第 ${Math.min(progress.done + 1, progress.total)} / ${progress.total} 批`
                      : `已完成 ${progress.done} / ${progress.total} 批`}
                    {' · 新增 ' + progress.added + ' · 重复跳过 ' + progress.duplicates}
                  </p>
                  <progress max={progress.total} value={progress.done} style={{ width: '100%' }} />
                </div>
              )}
            </>
          ) : (
            <>
              <label className="hs-toggle">
                <span>
                  <b>启用本群历史同步</b>
                  <small>关闭后保留已有记录，实时接话不受影响。</small>
                </span>
                <input
                  aria-label="启用本群历史同步"
                  type="checkbox"
                  checked={draft.enabled}
                  onChange={(e) => edit({ ...draft, enabled: e.target.checked })}
                />
              </label>
              <label className="hs-field">
                <b>同步来源</b>
                <select
                  className="input"
                  aria-label="同步来源"
                  value={draft.mode}
                  onChange={(e) => edit({ ...draft, mode: e.target.value as SyncSettings['mode'] })}
                >
                  {Object.entries(modes).map(([v, s]) => (
                    <option key={v} value={v}>
                      {s}
                    </option>
                  ))}
                </select>
                <small>{help[draft.mode]}</small>
              </label>
              <div className="hs-numbers">
                {numbers.map(([k, label, unit, min, max]) => (
                  <label className="hs-field" key={k}>
                    <b>{label}</b>
                    <input
                      className="input"
                      type="number"
                      aria-label={label}
                      required
                      min={min}
                      max={max}
                      step={1}
                      value={draft[k] || ''}
                      onChange={(e) => edit({ ...draft, [k]: Number(e.target.value) })}
                    />
                    <small>
                      {min}–{max} {unit}
                    </small>
                  </label>
                ))}
              </div>
              <small>
                自动补收缓存从首次入库起保留至少 30 天，取本群回看与记忆召回天数中的较长值，最长 365 天。清理缓存不影响微信原消息、历史库和手动导入的记录。
              </small>
              <label className="hs-toggle">
                <span>
                  <b>写入长期记忆索引</b>
                  <small>将核实后的补收文字纳入本群记忆并按节奏自动提炼结构化事实。索引数量与记忆事实数量分开统计。</small>
                </span>
                <input
                  aria-label="写入长期记忆索引"
                  type="checkbox"
                  checked={draft.memory_enabled}
                  onChange={(e) => edit({ ...draft, memory_enabled: e.target.checked })}
                />
              </label>
            </>
          )}
          <p className="hs-safe">
            <ShieldCheck size={16} /> 历史消息只入库，不触发回复。
          </p>
          {error && (
            <p role="alert" className="hs-error">
              {error}
            </p>
          )}
        </fieldset>
        <footer>
          {importing && busy ? (
            <button
              type="button"
              className="btn"
              onClick={() => {
                cancelled.current = true
              }}
            >
              暂停导入
            </button>
          ) : (
            <button type="button" className="btn" disabled={busy} onClick={() => close()}>
              取消
            </button>
          )}
          {importing && !busy && progress?.failedAt != null && file ? (
            <button
              type="button"
              className="btn primary"
              disabled={!allowed}
              onClick={() => void runImport(progress.failedAt)}
            >
              继续导入（第 {progress.failedAt + 1} 批起）
            </button>
          ) : (
            <button className="btn primary" type="submit" disabled={busy || !ready}>
              {busy ? '正在提交…' : importing ? '确认导入' : '保存设置'}
            </button>
          )}
        </footer>
      </form>
    </dialog>
  )
}
