const kinds = ['text', 'image', 'sticker', 'video', 'voice', 'link_or_file']
const maxFileBytes = 20 * 1024 * 1024
const maxRows = 50_000
const maxBatchCount = 500
const maxBatchBytes = 420 * 1024
const encoder = new TextEncoder()

export type ImportRow = { id: string; at: number; sender: string; text: string; kind: string }
export type ImportFormat = 'workspace' | 'chatlab' | 'jsonl' | 'csv' | 'txt'
export type ImportPreview = {
  format: ImportFormat
  formatLabel: string
  messages: ImportRow[]
  duplicates: number
  skipped: number
  batches: number
  earliest: number
  latest: number
  sample: ImportRow[]
  note: string
}

const formatLabels: Record<ImportFormat, string> = {
  workspace: '工作台 JSON',
  chatlab: 'ChatLab 0.0.2 JSON',
  jsonl: 'JSONL 单群记录',
  csv: 'CSV 单群记录',
  txt: '微信 TXT 导出',
}

function fields(value: unknown, allowed?: string[]): value is Record<string, unknown> {
  return (
    !!value &&
    typeof value === 'object' &&
    !Array.isArray(value) &&
    (!allowed || Object.keys(value).every((k) => allowed.includes(k)))
  )
}
const trimmed = (v: unknown) => (typeof v === 'string' ? v.trim() : '')
const clip = (s: string, n: number) => Array.from(s).slice(0, n).join('')

function parseTimestamp(value: unknown, nowSec: number): number | null {
  if (typeof value === 'number') {
    if (Number.isSafeInteger(value) && value >= 946684800 && value <= nowSec + 60) return value
    return null
  }
  const s = trimmed(value)
  if (!s) return null
  if (/^\d{10}$/.test(s)) {
    const n = Number(s)
    return n >= 946684800 && n <= nowSec + 60 ? n : null
  }
  const beijing = s.match(/^(\d{4})[-/](\d{1,2})[-/](\d{1,2})[ T](\d{1,2}):(\d{2})(?::(\d{2}))?$/)
  if (beijing) {
    const [, y, mo, d, h, mi, sec] = beijing
    const t = Math.floor(
      Date.UTC(Number(y), Number(mo) - 1, Number(d), Number(h), Number(mi), Number(sec || '0')) / 1000 -
        8 * 3600,
    )
    return t >= 946684800 && t <= nowSec + 60 ? t : null
  }
  const parsed = Date.parse(s)
  if (Number.isFinite(parsed)) {
    const t = Math.floor(parsed / 1000)
    return t >= 946684800 && t <= nowSec + 60 ? t : null
  }
  return null
}

async function sha256Hex(payload: string): Promise<string> {
  if (!globalThis.crypto?.subtle) throw Error('部分记录缺少消息 ID，请通过 HTTPS 打开工作台后重试。')
  const hash = await crypto.subtle.digest('SHA-256', encoder.encode(payload))
  return Array.from(new Uint8Array(hash), (x) => x.toString(16).padStart(2, '0')).join('')
}

function normalizeKind(raw: unknown): string {
  const s = trimmed(raw).toLowerCase()
  if (!s || s === 'text' || s === '文字' || s === '文本') return 'text'
  if (s === 'image' || s === 'img' || s === '图片') return 'image'
  if (s === 'sticker' || s === 'emoji' || s === '表情') return 'sticker'
  if (s === 'voice' || s === 'audio' || s === '语音') return 'voice'
  if (s === 'video' || s === '视频') return 'video'
  if (s === 'link_or_file' || s === 'link' || s === 'file' || s === 'app' || s === '链接' || s === '文件')
    return 'link_or_file'
  return ''
}

function extractReadableRichText(raw: Record<string, unknown>, baseLabel: string): { kind: string; text: string } {
  const objContent = fields(raw.content) ? raw.content : undefined
  const extra = fields(raw.extra) ? raw.extra : undefined
  const pick = (...vals: unknown[]) => vals.map(trimmed).find(Boolean) || ''
  const title = pick(raw.title, objContent?.title, extra?.title, raw.fileName, objContent?.fileName, extra?.fileName, raw.name, objContent?.name)
  const desc = pick(raw.description, raw.des, objContent?.description, objContent?.des, extra?.description, extra?.des, typeof raw.content === 'string' ? raw.content : '')
  const cleanTitle = title.replace(/\s+/g, ' ').trim()
  const cleanDesc = desc.replace(/\s+/g, ' ').trim()
  if (cleanTitle || (cleanDesc && cleanDesc !== baseLabel)) {
    const parts = [cleanTitle, cleanDesc && cleanDesc !== cleanTitle ? clip(cleanDesc, 200) : ''].filter(Boolean)
    return { kind: 'text', text: clip(`${baseLabel} ${parts.join(' - ')}`, 8192) }
  }
  return { kind: 'link_or_file', text: baseLabel }
}

// Split validated messages into sequential HTTP requests strictly under the
// backend's 500-row / 512 KiB per-request ceiling.
export function chunkImportMessages(
  messages: ImportRow[],
  chat: string,
  maxCount = maxBatchCount,
  maxBytes = maxBatchBytes,
): ImportRow[][] {
  const chunks: ImportRow[][] = []
  let current: ImportRow[] = []
  const baseOverhead = encoder.encode(JSON.stringify({ action: 'import', chat, messages: [] })).length + 64
  let currentBytes = baseOverhead
  for (const row of messages) {
    const rowBytes = encoder.encode(JSON.stringify(row)).length + 1
    if (current.length > 0 && (current.length >= maxCount || currentBytes + rowBytes > maxBytes)) {
      chunks.push(current)
      current = []
      currentBytes = baseOverhead
    }
    current.push(row)
    currentBytes += rowBytes
  }
  if (current.length > 0) chunks.push(current)
  return chunks
}

// ChatLab 0.0.2: https://docs.chatlab.fun/cn/standard/chatlab-format
// Explicit allowlist. Never mistake a recall, system event or payment for
// something a group member said. Attachments retain readable title/description
// when present, otherwise a compact placeholder.
const chatLabMedia = new Map<number, [string, string]>([
  [1, ['image', '[图片]']],
  [2, ['voice', '[语音]']],
  [3, ['video', '[视频]']],
  [4, ['link_or_file', '[文件]']],
  [5, ['sticker', '[表情]']],
  [7, ['link_or_file', '[链接]']],
  [24, ['link_or_file', '[分享]']],
  [26, ['link_or_file', '[转发]']],
])

async function convertChatLab(parsed: Record<string, unknown>, chat: string, input: unknown[]) {
  const meta = parsed.meta
  if (
    !fields(parsed, ['chatlab', 'meta', 'members', 'messages']) ||
    !fields(parsed.chatlab) ||
    parsed.chatlab.version !== '0.0.2'
  )
    throw Error('仅支持 ChatLab 0.0.2 的单群 JSON。')
  if (!fields(meta) || meta.platform !== 'wechat' || meta.type !== 'group')
    throw Error('只接受微信单群记录，私聊及其他平台记录不能导入。')
  if (meta.name !== chat) throw Error('文件中的群名与当前群不一致，请核对后重新选择。')
  if (meta.ownerId != null && !trimmed(meta.ownerId)) throw Error('ChatLab 账号标识无效，无法排除本人消息。')
  if (!Array.isArray(parsed.members)) throw Error('ChatLab 文件缺少成员列表。')
  const owner = trimmed(meta.ownerId)
  const names = new Map<string, string>()
  for (const member of parsed.members) {
    if (!fields(member) || !trimmed(member.platformId)) throw Error('ChatLab 文件中的成员标识无效。')
    const key = trimmed(member.platformId)
    const name = trimmed(member.groupNickname) || trimmed(member.accountName)
    if (names.has(key) && names.get(key) !== name) throw Error('同一成员标识对应不同名称，请核对文件。')
    names.set(key, name)
  }

  // First pass: index referenced messages so replyToMessageId can preserve quote context.
  const msgIndex = new Map<string, { sender: string; text: string }>()
  for (const raw of input) {
    if (!fields(raw)) continue
    const pid = trimmed(raw.platformMessageId)
    if (!pid) continue
    const author = trimmed(raw.sender)
    const sender = trimmed(raw.groupNickname) || trimmed(raw.accountName) || names.get(author) || ''
    const content = typeof raw.content === 'string' ? raw.content.trim().replaceAll('\r\n', '\n') : ''
    if (sender && content) {
      msgIndex.set(pid, { sender, text: clip(content.replace(/\s+/g, ' '), 80) })
    }
  }

  let own = 0,
    skipped = 0
  const rows: ImportRow[] = []
  const repeats = new Map<string, number>()
  const authors = new Map<string, string>()
  for (const [index, raw] of input.entries()) {
    const invalid = '第 ' + (index + 1) + ' 条 ChatLab 记录格式有误。'
    if (!fields(raw) || typeof raw.type !== 'number' || !Number.isSafeInteger(raw.type)) throw Error(invalid)
    const author = trimmed(raw.sender)
    if (owner && author === owner) {
      own++
      continue
    }
    const media = chatLabMedia.get(raw.type)
    if (!media && raw.type !== 0 && raw.type !== 25) {
      skipped++
      continue
    }
    const sender = trimmed(raw.groupNickname) || trimmed(raw.accountName) || names.get(author)
    if (!author || !sender) throw Error(invalid)
    if (raw.content != null && typeof raw.content !== 'string' && !fields(raw.content)) throw Error(invalid)
    let kind: string
    let text: string
    if (media && raw.type !== 4 && raw.type !== 7 && raw.type !== 24 && raw.type !== 26) {
      kind = media[0]
      text = media[1]
    } else if (media) {
      const rich = extractReadableRichText(raw, media[1])
      kind = rich.kind
      text = rich.text
    } else {
      kind = 'text'
      text = typeof raw.content === 'string' ? raw.content.trim().replaceAll('\r\n', '\n') : ''
      const replyId = trimmed(raw.replyToMessageId)
      if (replyId && msgIndex.has(replyId)) {
        const ref = msgIndex.get(replyId)!
        const quotePrefix = `（引用 ${ref.sender}: ${ref.text}）`
        text = text ? clip(`${quotePrefix} ${text}`, 8192) : quotePrefix
      }
    }
    if (!text) {
      skipped++
      continue
    }
    const at = raw.timestamp
    if (typeof at !== 'number' || !Number.isSafeInteger(at)) throw Error(invalid)
    if (raw.platformMessageId != null && typeof raw.platformMessageId !== 'string') throw Error(invalid)
    let id = trimmed(raw.platformMessageId)
    if (!id) {
      const hex = await sha256Hex(JSON.stringify([chat, author, at, raw.type, text]))
      const ordinal = (repeats.get(hex) || 0) + 1
      repeats.set(hex, ordinal)
      id = 'chatlab:' + hex + ':' + ordinal
    }
    if (authors.has(id) && authors.get(id) !== author)
      throw Error('同一消息 ID 对应不同发言人，整份文件未上传。')
    authors.set(id, author)
    rows.push({ id, at, sender, text, kind })
  }
  if (!rows.length) throw Error('已排除本人消息和不受支持的类型，文件中没有可导入的记录。')
  return {
    rows,
    skipped,
    note:
      'ChatLab · ' +
      (owner ? '已排除本人 ' + own + ' 条' : '未提供 ownerId，无法排除本人') +
      ' · 另跳过 ' +
      skipped +
      ' 条不支持的消息',
  }
}

async function parseJsonl(rawText: string, chat: string, nowSec: number) {
  const lines = rawText.replace(/^\uFEFF/, '').split(/\r?\n/)
  const rows: ImportRow[] = []
  const repeats = new Map<string, number>()
  let skipped = 0
  let groupFiltered = 0
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim()
    if (!line) continue
    let obj: unknown
    try {
      obj = JSON.parse(line)
    } catch {
      throw Error(`JSONL 第 ${i + 1} 行不是合法 JSON。`)
    }
    if (!fields(obj)) throw Error(`JSONL 第 ${i + 1} 行须为 JSON 对象。`)
    const rowChat = trimmed(obj.chat) || trimmed(obj.group)
    if (rowChat && rowChat !== chat) {
      groupFiltered++
      continue
    }
    const sender =
      trimmed(obj.sender) || trimmed(obj.groupNickname) || trimmed(obj.nickname) || trimmed(obj.accountName) || trimmed(obj.name)
    const body = (trimmed(obj.text) || trimmed(obj.content) || trimmed(obj.message)).replaceAll('\r\n', '\n')
    const at = parseTimestamp(obj.at ?? obj.timestamp ?? obj.time, nowSec)
    const kind = normalizeKind(obj.kind ?? obj.type)
    if (!sender || !body || at == null || !kind) {
      skipped++
      continue
    }
    if (rows.length >= maxRows) throw Error(`单文件超过 ${maxRows.toLocaleString('zh-CN')} 条上限，请拆分后导入。`)
    let id = trimmed(obj.id) || trimmed(obj.platformMessageId)
    if (!id) {
      const hex = await sha256Hex(JSON.stringify([chat, at, sender, kind, body]))
      const ordinal = (repeats.get(hex) || 0) + 1
      repeats.set(hex, ordinal)
      id = `jsonl:${hex}:${ordinal}`
    }
    rows.push({ id, at, sender, text: clip(body, 8192), kind })
  }
  if (!rows.length) {
    throw Error(groupFiltered ? `文件中没有匹配「${chat}」的记录。` : 'JSONL 文件中没有可导入的有效消息。')
  }
  return {
    rows,
    skipped: skipped + groupFiltered,
    note: `JSONL 解析完成 · 跳过 ${skipped} 条无效行` + (groupFiltered ? ` · 过滤其他群 ${groupFiltered} 条` : ''),
  }
}

function parseCsvMatrix(text: string): string[][] {
  const input = text.replace(/^\uFEFF/, '')
  const rows: string[][] = []
  let row: string[] = []
  let cell = ''
  let quoted = false
  for (let i = 0; i < input.length; i++) {
    const ch = input[i]
    if (quoted) {
      if (ch === '"') {
        if (input[i + 1] === '"') {
          cell += '"'
          i++
        } else {
          quoted = false
        }
      } else {
        cell += ch
      }
    } else if (ch === '"') {
      quoted = true
    } else if (ch === ',') {
      row.push(cell)
      cell = ''
    } else if (ch === '\r') {
      if (input[i + 1] === '\n') i++
      row.push(cell)
      if (row.some((c) => c.trim().length > 0)) rows.push(row)
      row = []
      cell = ''
    } else if (ch === '\n') {
      row.push(cell)
      if (row.some((c) => c.trim().length > 0)) rows.push(row)
      row = []
      cell = ''
    } else {
      cell += ch
    }
  }
  row.push(cell)
  if (row.some((c) => c.trim().length > 0)) rows.push(row)
  return rows
}

async function parseCsv(rawText: string, chat: string, nowSec: number) {
  const matrix = parseCsvMatrix(rawText)
  if (matrix.length < 2) throw Error('CSV 文件至少需要表头和一条记录。')
  const headers = matrix[0].map((h) => h.trim().toLowerCase())
  const col = (...names: string[]) => headers.findIndex((h) => names.includes(h))
  const iAt = col('at', 'time', 'timestamp', '时间', '日期时间', '发送时间')
  const iSender = col('sender', 'nickname', 'name', 'groupnickname', '发言人', '发送者', '昵称', '成员')
  const iText = col('text', 'content', 'message', '内容', '消息', '正文', '消息内容')
  const iChat = col('chat', 'group', 'room', '群名', '群聊', '群组')
  const iKind = col('kind', 'type', '类型', '消息类型')
  const iId = col('id', 'message_id', 'msgid', '消息id', '编号')
  if (iAt < 0 || iSender < 0 || iText < 0) {
    throw Error('CSV 缺少必需列：时间、发言人、内容（支持中英文表头）。')
  }
  const rows: ImportRow[] = []
  const repeats = new Map<string, number>()
  let skipped = 0
  let groupFiltered = 0
  for (let r = 1; r < matrix.length; r++) {
    const line = matrix[r]
    if (iChat >= 0) {
      const rowChat = (line[iChat] || '').trim()
      if (rowChat && rowChat !== chat) {
        groupFiltered++
        continue
      }
    }
    const at = parseTimestamp(line[iAt], nowSec)
    const sender = (line[iSender] || '').trim()
    const body = (line[iText] || '').trim().replaceAll('\r\n', '\n')
    const kind = iKind >= 0 ? normalizeKind(line[iKind]) : 'text'
    if (at == null || !sender || !body || !kind) {
      skipped++
      continue
    }
    if (rows.length >= maxRows) throw Error(`单文件超过 ${maxRows.toLocaleString('zh-CN')} 条上限，请拆分后导入。`)
    let id = iId >= 0 ? (line[iId] || '').trim() : ''
    if (!id) {
      const hex = await sha256Hex(JSON.stringify([chat, at, sender, kind, body]))
      const ordinal = (repeats.get(hex) || 0) + 1
      repeats.set(hex, ordinal)
      id = `csv:${hex}:${ordinal}`
    }
    rows.push({ id, at, sender, text: clip(body, 8192), kind })
  }
  if (!rows.length) {
    throw Error(groupFiltered ? `CSV 中没有匹配「${chat}」的记录。` : 'CSV 文件中没有可导入的有效消息。')
  }
  return {
    rows,
    skipped: skipped + groupFiltered,
    note: `CSV 解析完成 · 跳过 ${skipped} 条无效行` + (groupFiltered ? ` · 过滤其他群 ${groupFiltered} 条` : ''),
  }
}

const systemTextRe = /(?:撤回了一条消息|加入了群聊|移出了群聊|修改群名为|拍了拍|邀请.*加入了群聊)/

async function parseWeChatTxt(rawText: string, chat: string, nowSec: number) {
  const lines = rawText.replace(/^\uFEFF/, '').split(/\r?\n/)
  const patterns: Array<{ re: RegExp; extract: (m: RegExpMatchArray) => [string, string, string] }> = [
    // [2026-01-01 12:30:00] 发言人: 正文
    {
      re: /^\[(\d{4}[-/]\d{1,2}[-/]\d{1,2}[ T]\d{1,2}:\d{2}(?::\d{2})?)\]\s+([^:：\r\n]{1,64})[:：]\s*(.*)$/,
      extract: (m) => [m[1], m[2].trim(), m[3]],
    },
    // 2026-01-01 12:30:00 发言人
    {
      re: /^(\d{4}[-/]\d{1,2}[-/]\d{1,2}[ T]\d{1,2}:\d{2}(?::\d{2})?)\s+([^\r\n]{1,64})$/,
      extract: (m) => [m[1], m[2].trim(), ''],
    },
    // 发言人 2026-01-01 12:30:00
    {
      re: /^([^\r\n]{1,64}?)\s+(\d{4}[-/]\d{1,2}[-/]\d{1,2}[ T]\d{1,2}:\d{2}(?::\d{2})?)$/,
      extract: (m) => [m[2], m[1].trim(), ''],
    },
  ]

  const draft: Array<{ atStr: string; sender: string; bodyLines: string[] }> = []
  let current: { atStr: string; sender: string; bodyLines: string[] } | null = null
  for (const rawLine of lines) {
    const line = rawLine.trimEnd()
    let matched = false
    for (const pat of patterns) {
      const m = line.match(pat.re)
      if (!m) continue
      const [atStr, sender, inlineBody] = pat.extract(m)
      if (!sender || sender === '系统消息' || sender === '系统通知') continue
      if (current) draft.push(current)
      current = { atStr, sender, bodyLines: inlineBody ? [inlineBody] : [] }
      matched = true
      break
    }
    if (!matched && current) {
      if (line.trim() || current.bodyLines.length > 0) current.bodyLines.push(line)
    }
  }
  if (current) draft.push(current)

  if (!draft.length) {
    throw Error('未识别到常见的微信 TXT 时间戳格式（如「2026-01-01 12:30:00 发言人」）。')
  }

  const rows: ImportRow[] = []
  const repeats = new Map<string, number>()
  let skipped = 0
  for (const entry of draft) {
    const body = entry.bodyLines.join('\n').trim()
    const at = parseTimestamp(entry.atStr, nowSec)
    if (at == null || !body || systemTextRe.test(body)) {
      skipped++
      continue
    }
    if (rows.length >= maxRows) throw Error(`单文件超过 ${maxRows.toLocaleString('zh-CN')} 条上限，请拆分后导入。`)
    const kind =
      body === '[图片]'
        ? 'image'
        : body === '[表情]' || body === '[动画表情]'
          ? 'sticker'
          : body === '[语音]'
            ? 'voice'
            : body === '[视频]'
              ? 'video'
              : 'text'
    const clipped = clip(body, 8192)
    const hex = await sha256Hex(JSON.stringify([chat, at, entry.sender, kind, clipped]))
    const ordinal = (repeats.get(hex) || 0) + 1
    repeats.set(hex, ordinal)
    rows.push({ id: `txt:${hex}:${ordinal}`, at, sender: entry.sender, text: clipped, kind })
  }
  if (!rows.length) throw Error('TXT 文件中没有可导入的有效消息（可能全部为系统提示或无效时间）。')
  return {
    rows,
    skipped,
    note: `微信 TXT 解析完成 · 跳过 ${skipped} 条系统或无效记录`,
  }
}

function validateNormalized(
  rows: unknown[],
  chat: string,
  nowSec: number,
): { messages: ImportRow[]; duplicates: number } {
  if (!rows.length || rows.length > maxRows) {
    throw Error(`每次可导入 1 到 ${maxRows.toLocaleString('zh-CN')} 条记录。`)
  }
  const seen = new Map<string, string>()
  const messages = rows.map((m: unknown, i): ImportRow => {
    const prefix = '第 ' + (i + 1) + ' 条记录'
    if (!fields(m, ['id', 'at', 'sender', 'text', 'kind'])) throw Error(prefix + '格式有误或包含额外字段。')
    function check(value: unknown, name: string, max: number, body = false) {
      const s = typeof value === 'string' ? value.trim() : ''
      if (!s || Array.from(s).length > max || (body ? s.includes('\0') : /\p{Cc}/u.test(s)))
        throw Error(prefix + '的' + name + '无效，须为 1 至 ' + max + ' 个有效字符。')
      return s
    }
    const id = check(m.id, '消息 ID', 192)
    const sender = check(m.sender, '发言人', 128)
    const text = check(
      typeof m.text === 'string' ? m.text.replaceAll('\r\n', '\n') : m.text,
      '内容',
      8192,
      true,
    )
    const kind = m.kind === undefined ? 'text' : m.kind
    const at = m.at
    if (typeof kind !== 'string' || !kinds.includes(kind)) throw Error(prefix + '的消息类型不受支持。')
    if (typeof at !== 'number' || !Number.isSafeInteger(at) || at < 946684800 || at > nowSec + 60)
      throw Error(prefix + '的时间无效。请使用 2000 年起至当前的 Unix 时间戳，单位为秒。')
    const row = { id, at, sender, text, kind }
    const fingerprint = JSON.stringify(row)
    if (seen.has(id) && seen.get(id) !== fingerprint)
      throw Error(prefix + '与同一 ID 的另一条消息冲突，整份文件未上传。')
    seen.set(id, fingerprint)
    return row
  })
  return { messages, duplicates: messages.length - seen.size }
}

// Read only narrowly defined message exports. Parsing runs locally in the
// browser; oversized files are automatically split into <=500-row / <=420 KiB batches.
export async function readFile(file: File, chat: string): Promise<ImportPreview> {
  const lower = file.name.toLowerCase()
  const isJson = /\.json$/.test(lower)
  const isJsonl = /\.(jsonl|ndjson)$/.test(lower)
  const isCsv = /\.csv$/.test(lower)
  const isTxt = /\.txt$/.test(lower)
  if (!isJson && !isJsonl && !isCsv && !isTxt) {
    throw Error('请选择 .json、.jsonl、.csv 或 .txt 格式的聊天记录。')
  }
  if (file.size > maxFileBytes) throw Error('文件超过 20 MiB，请先拆分后导入。')
  let rawText: string
  try {
    rawText = new TextDecoder('utf-8', { fatal: true }).decode(await file.arrayBuffer())
  } catch {
    throw Error('无法读取文件，请检查 UTF-8 编码。')
  }
  const nowSec = Math.floor(Date.now() / 1000)
  let format: ImportFormat
  let rows: unknown[]
  let skipped = 0
  let note = ''
  if (isJson) {
    let parsed: unknown
    try {
      parsed = JSON.parse(rawText)
    } catch {
      throw Error('无法读取文件，请检查 UTF-8 编码和 JSON 格式。')
    }
    if (!fields(parsed) || !Array.isArray(parsed.messages))
      throw Error('缺少 messages 数组。请对照下方示例检查。')
    if (!parsed.messages.length || parsed.messages.length > maxRows)
      throw Error(`单文件可导入 1 到 ${maxRows.toLocaleString('zh-CN')} 条记录。`)
    const chatLab = Object.hasOwn(parsed, 'chatlab')
    if (!chatLab && !fields(parsed, ['chat', 'messages'])) throw Error('文件只能包含 chat 和 messages 两个字段。')
    if (!chatLab && parsed.chat !== chat) throw Error('文件中的群名与当前群不一致，请核对后重新选择。')
    if (chatLab) {
      format = 'chatlab'
      const out = await convertChatLab(parsed, chat, parsed.messages)
      rows = out.rows
      skipped = out.skipped
      note = out.note
    } else {
      format = 'workspace'
      rows = parsed.messages
    }
  } else if (isJsonl) {
    format = 'jsonl'
    const out = await parseJsonl(rawText, chat, nowSec)
    rows = out.rows
    skipped = out.skipped
    note = out.note
  } else if (isCsv) {
    format = 'csv'
    const out = await parseCsv(rawText, chat, nowSec)
    rows = out.rows
    skipped = out.skipped
    note = out.note
  } else {
    format = 'txt'
    const out = await parseWeChatTxt(rawText, chat, nowSec)
    rows = out.rows
    skipped = out.skipped
    note = out.note
  }

  const { messages, duplicates } = validateNormalized(rows, chat, nowSec)
  const chunks = chunkImportMessages(messages, chat)
  let earliest = messages[0].at
  let latest = messages[0].at
  for (const m of messages) {
    if (m.at < earliest) earliest = m.at
    if (m.at > latest) latest = m.at
  }
  return {
    format,
    formatLabel: formatLabels[format],
    messages,
    duplicates,
    skipped,
    batches: chunks.length,
    earliest,
    latest,
    sample: messages.slice(0, 3),
    note,
  }
}
