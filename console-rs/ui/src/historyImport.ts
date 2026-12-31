const kinds = ['text', 'image', 'sticker', 'video', 'voice', 'link_or_file']
const limit = 512 * 1024
type Row = { id: string; at: number; sender: string; text: string; kind: string }
function fields(value: unknown, allowed?: string[]): value is Record<string, unknown> {
  return (
    !!value &&
    typeof value === 'object' &&
    !Array.isArray(value) &&
    (!allowed || Object.keys(value).every((k) => allowed.includes(k)))
  )
}
const trimmed = (v: unknown) => (typeof v === 'string' ? v.trim() : '')
// ChatLab 0.0.2: https://docs.chatlab.fun/cn/standard/chatlab-format
// Explicit allowlist. Never mistake a recall, system event or payment for
// something a group member said. Attachments are represented by text only.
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
async function convert(parsed: Record<string, unknown>, chat: string, input: unknown[]) {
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
  let own = 0,
    skipped = 0
  const rows = []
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
    if (raw.content != null && typeof raw.content !== 'string') throw Error(invalid)
    const text = media ? media[1] : trimmed(raw.content).replaceAll('\r\n', '\n')
    const kind = media ? media[0] : 'text'
    const at = raw.timestamp
    if (raw.platformMessageId != null && typeof raw.platformMessageId !== 'string') throw Error(invalid)
    let id = trimmed(raw.platformMessageId)
    if (!id) {
      if (!globalThis.crypto?.subtle) throw Error('部分记录缺少消息 ID，请通过 HTTPS 打开工作台后重试。')
      // Equal messages in the same second may be two real rows. Count
      // occurrences inside their own content bucket, never by file index.
      const input = JSON.stringify([chat, author, at, raw.type, text])
      const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(input))
      const hex = Array.from(new Uint8Array(hash), (x) => x.toString(16).padStart(2, '0')).join('')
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
    note:
      'ChatLab · ' +
      (owner ? '已排除本人 ' + own + ' 条' : '未提供 ownerId，无法排除本人') +
      ' · 另跳过 ' +
      skipped +
      ' 条不支持的消息',
  }
}

// Read only a narrowly defined message export. No file metadata, extra fields,
// credentials or unparsed bytes are uploaded to the workspace.
export async function readFile(file: File, chat: string) {
  if (!/\.json$/i.test(file.name)) throw Error('请选择 .json 格式的聊天记录。')
  if (file.size > limit) throw Error('文件超过 512 KiB，请分批导入。')
  let parsed: unknown
  try {
    parsed = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(await file.arrayBuffer()))
  } catch {
    throw Error('无法读取文件，请检查 UTF-8 编码和 JSON 格式。')
  }
  if (!fields(parsed) || !Array.isArray(parsed.messages))
    throw Error('缺少 messages 数组。请对照下方示例检查。')
  if (!parsed.messages.length || parsed.messages.length > 500) throw Error('每次可导入 1 到 500 条记录。')
  const chatLab = Object.hasOwn(parsed, 'chatlab')
  if (!chatLab && !fields(parsed, ['chat', 'messages'])) throw Error('文件只能包含 chat 和 messages 两个字段。')
  if (!chatLab && parsed.chat !== chat) throw Error('文件中的群名与当前群不一致，请核对后重新选择。')
  const { rows, note } = chatLab
    ? await convert(parsed, chat, parsed.messages)
    : { rows: parsed.messages, note: '' }
  const seen = new Map<string, string>()
  const messages = rows.map((m: unknown, i): Row => {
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
    if (typeof at !== 'number' || !Number.isSafeInteger(at) || at < 946684800 || at > Date.now() / 1000 + 60)
      throw Error(prefix + '的时间无效。请使用 2000 年起至当前的 Unix 时间戳，单位为秒。')
    const row = { id, at, sender, text, kind }
    const fingerprint = JSON.stringify(row)
    if (seen.has(id) && seen.get(id) !== fingerprint)
      throw Error(prefix + '与同一 ID 的另一条消息冲突，整份文件未上传。')
    seen.set(id, fingerprint)
    return row
  })
  if (new TextEncoder().encode(JSON.stringify({ action: 'import', chat, messages })).length > limit)
    throw Error('记录展开后超过 512 KiB，请分批导入。')
  return { messages, duplicates: messages.length - seen.size, note }
}
