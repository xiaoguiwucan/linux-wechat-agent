import { useEffect, useState, type ReactNode } from 'react'
import { ChartNoAxesCombined, Plus, RefreshCw, Sparkles } from 'lucide-react'
import { api } from './api'

type Review = {
  subject?: string
  reason?: string
  candidate?: string
  confidence_pct?: number | null
  threshold_pct?: number | null
  base_pct?: number | null
  interest_pct?: number | null
  intrusion_pct?: number | null
  value_pct?: number | null
  natural_pct?: number | null
  audience?: string
  dynamic?: boolean
  modifiers?: { label: string; delta: number }[]
  kind?: string
  verdict?: string
  profile_available?: boolean
  quiet_seconds?: number | null
  recent_joins?: number | null
}
type Entry = {
  time: string
  id: number
  delivery?: string
  reason?: string
  topic_candidate?: string
  topic_kind?: string
  topic_public?: boolean
  topic_limited?: boolean
  confidence?: number | null
  topic_review_detail?: Review | null
}
type Profile = {
  enabled: boolean
  manual: string[]
  learned: { name: string; count: number; speakers: number; weight: number }[]
}
type Insights = { chat: string; profile: Profile; items: Entry[] }

const delivery: Record<string, string> = {
  confirmed: '已确认发送',
  uncertain: '发送结果待核实',
  pending: '等待投递确认',
  failed: '投递失败',
  skipped: '未发送',
  cancelled: '已取消',
  draft: '草稿 · 未发送',
  observed: '仅观察 · 未发送',
}
const verdict: Record<string, string> = {
  reply: '值得接话',
  silent: '保持安静',
  directed: '不插话',
  redundant: '已有相似回复',
  blocked: '已拦截',
  unavailable: '判断不可用',
}
const kinds: Record<string, string> = { text: '文字', image: '图片', article: '文章', folded: '折叠消息' }
const audience: Record<string, string> = { group: '公开讨论', directed: '有指定对象', unclear: '对象不明' }
const timeFmt = new Intl.DateTimeFormat('zh-CN', {
  month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit',
  timeZone: 'Asia/Shanghai', hour12: false,
})
function title(item: Entry) {
  const review = item.topic_review_detail
  const at = Date.parse(item.time)
  return [
    Number.isFinite(at) ? timeFmt.format(at) : '',
    kinds[review?.kind || item.topic_candidate || item.topic_kind || ''],
    item.topic_public && review?.audience === 'group' ? review.subject : '',
    delivery[item.delivery || ''] || '投递未知',
  ].filter(Boolean).join(' · ')
}

function Breakdown({ review }: { review: Review }) {
  const { confidence_pct: confidence, threshold_pct: threshold, base_pct: base } = review
  const metrics = [
    ['补充价值', review.value_pct],
    ['自然度', review.natural_pct],
    ['兴趣匹配', review.interest_pct],
    ['打扰风险', review.intrusion_pct],
  ] as const
  return (
    <>
      {(confidence != null || threshold != null) && (
        <>
          <div className="dx-meter-label">
            <span>接话把握 {confidence != null ? confidence + '%' : '未评估'}</span>
            {threshold != null && <span>{review.dynamic ? '动态' : '固定'}门槛 {threshold}%</span>}
          </div>
          <div className="dx-meter" aria-hidden="true">
            {confidence != null && <i style={{ width: confidence + '%' }} />}
            {threshold != null && <b style={{ left: threshold + '%' }} />}
          </div>
        </>
      )}
      {(metrics.some(([, n]) => n != null) || !!review.modifiers?.length ||
        review.quiet_seconds != null || review.recent_joins != null) && (
        <details className="dx-factor">
          <summary>查看判断依据</summary>
          <small>
            {[
              review.quiet_seconds != null && '群聊间隔 ' + review.quiet_seconds + ' 秒',
              review.recent_joins != null && '近一小时接话 ' + review.recent_joins + ' 次',
            ].filter(Boolean).join(' · ')}
          </small>
          {review.dynamic && base != null && (
            <small>
              基础门槛 {base}%
              {review.modifiers?.map(({ label, delta }, i) => (
                <span key={i}> · {label} {delta > 0 ? '+' : ''}{delta} 点</span>
              ))}
              {threshold != null && ' · 最终 ' + threshold + '%'}
            </small>
          )}
          <div className="dx-metric-grid">
            {metrics.map(([label, n]) => n != null && (
              <div key={label} data-risk={label === '打扰风险'}>
                <small>{label}</small>
                <strong>{n}%</strong>
                <div className="dx-meter" aria-hidden="true"><i style={{ width: n + '%' }} /></div>
              </div>
            ))}
          </div>
        </details>
      )}
    </>
  )
}

function History({ items, preview }: { items: Entry[]; preview: boolean }) {
  // Follow the newest decision unless the operator chose an earlier record.
  const [selected, select] = useState('')
  const item = items.find((entry) => String(entry.id) === selected) || items[0]
  if (!item) return <small>本群暂无接话判断。开启观察或低频接话后，等待群友发来新消息。</small>
  const review = item.topic_review_detail
  const historical = !review && typeof item.confidence === 'number' && item.confidence > 0 && item.confidence <= 1
    ? Math.round(item.confidence * 100) : null
  const isPublic = item.topic_public && review?.audience === 'group'
  const status = item.delivery || ''
  const tone = status === 'confirmed' ? 'good' : ['uncertain', 'failed'].includes(status) ? 'warn' : undefined
  const notes = [item.reason && !review?.reason?.includes(item.reason) ? item.reason : '', review?.reason].filter(Boolean)
  return (
    <>
      <select aria-label="查看接话记录" value={item === items[0] ? '' : selected} onChange={(e) => select(e.target.value)}>
        {items.map((entry, i) => (
          <option key={entry.id} value={i === 0 ? '' : entry.id}>
            {i === 0 && '最新 · '}{title(entry)}
          </option>
        ))}
      </select>
      <div className="dx-review" key={item.id}>
        <div className="dx-review-top">
          <strong>{verdict[review?.verdict || ''] || (item.topic_limited ? '受接话限制' : '接话判断')}</strong>
          <small>{audience[review?.audience || '']}</small>
          <b data-tone={tone}>{delivery[status] || '投递未知'}</b>
        </div>
        {isPublic && review?.subject && <strong>{review.subject}</strong>}
        {notes.map((text) => <small key={text}>{text}</small>)}
        {review?.profile_available === false && <small data-tone="warn">本次未能读取本群兴趣画像。</small>}
        {historical != null && <small>历史把握 {historical}% · 当时未记录门槛与判断详情</small>}
        {preview && isPublic && review?.candidate && (
          <p><span>候选句</span>{review.candidate}</p>
        )}
        {review && <Breakdown review={review} />}
      </div>
    </>
  )
}

function Learned({ profile, topics, onAdd }: { profile: Profile; topics: string; onAdd: (s: string) => void }) {
  if (!profile.enabled) return <small>本群尚未开启自动学习。</small>
  if (!profile.learned.length) return <small>近期公开讨论还不足以形成画像，可手动填写偏好。</small>
  const key = (name: string) => name.trim().replaceAll(' ', '').toLowerCase()
  const manual = topics.split(/[,，、\n;；]/).map(key)
  return (
    <>
      <small>按本群公开讨论归纳，点击 + 加入偏好，保存后生效。</small>
      <div className="dx-interests">
        {profile.learned.map(({ name, count, speakers, weight }) => {
          const added = manual.includes(key(name))
          const next = [topics.trim(), name].filter(Boolean).join('、')
          const full = Array.from(next).length > 160
          return (
            <button
              type="button"
              key={name}
              aria-label={name + (added ? '已加入偏好' : full ? '超出偏好字数' : '加入偏好')}
              title={name + ' · ' + count + ' 次独立提及 · ' + speakers + ' 人 · 权重 ' + weight}
              disabled={added || full}
              onClick={() => onAdd(next)}
            >
              {name}
              <small>{count} 次 · {speakers} 人</small>
              {added ? '已添加' : full ? '字数不足' : <Plus size={14} />}
            </button>
          )
        })}
      </div>
    </>
  )
}

type Props = {
  chat: string
  preview: boolean
  learning: boolean
  topics: string
  onAdd: (s: string) => void
  children: ReactNode
}
export function TopicInsights({ chat, preview, learning, topics, onAdd, children }: Props) {
  const [data, setData] = useState<Insights>()
  const [refresh, setRefresh] = useState(0)
  const [refreshing, setRefreshing] = useState(false)
  const [error, setError] = useState(false)
  useEffect(() => {
    let valid = true
    let running = false
    async function load() {
      if (running) return
      running = true
      try {
        const result = await api<Insights>('/v1/topic-insights?chat=' + encodeURIComponent(chat))
        if (!valid) return
        if (result.chat !== chat || !Array.isArray(result.items) ||
          !Array.isArray(result.profile?.learned) || !Array.isArray(result.profile?.manual))
          throw new Error('invalid insights')
        setData(result)
        setError(false)
      } catch {
        if (valid) setError(true)
      } finally {
        running = false
        if (valid) setRefreshing(false)
      }
    }
    void load()
    const id = window.setInterval(() => { if (!document.hidden) void load() }, 10000)
    return () => {
      valid = false
      window.clearInterval(id)
    }
  }, [chat, refresh])
  return (
    <div className="dx-insights">
      <h3>
        <ChartNoAxesCombined size={17} />
        本群接话判断
        <button
          type="button"
          disabled={refreshing}
          onClick={() => {
            setRefreshing(true)
            setRefresh((n) => n + 1)
          }}
        >
          <RefreshCw size={14} />{refreshing ? '刷新中…' : '刷新判断'}
        </button>
      </h3>
      {error && (
        <small role="alert" data-tone="warn">
          {data ? '刷新失败，当前为上次记录。' : '暂时无法读取判断与画像，可刷新重试。'}
        </small>
      )}
      {data ? <History items={data.items} preview={preview} /> : !error && <small>正在核对历史记录…</small>}
      <h3 className="dx-subtitle">
        <Sparkles size={17} />本群兴趣画像
        {data && (
          <small>当前 · 手动 {data.profile.manual.length} 项 · 学习 {data.profile.learned.length} 项</small>
        )}
      </h3>
      {learning && data && <Learned profile={data.profile} topics={topics} onAdd={onAdd} />}
      {!learning && <small>自动学习关闭时只使用手动偏好。</small>}
      {children}
    </div>
  )
}
