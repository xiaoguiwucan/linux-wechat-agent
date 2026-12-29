import { Clock3, MessagesSquare, RotateCcw, Sparkles } from 'lucide-react'

export const activity = { quiet: '安静', normal: '正常', active: '活跃', wild: '发疯' }
const fields = {
  threshold: ['评分门槛', 100],
  semantic_low: ['语义判断下限', 100],
  semantic_high: ['语义判断上限', 100],
  followup_seconds: ['连续对话时长（秒）', 3600],
  min_interval_seconds: ['最小回复间隔（秒）', 86400],
  hourly_limit: ['每小时回复上限', 1000],
  streak_limit: ['连续回复上限', 1000],
  send_delay_min_seconds: ['最短发送延时（秒）', 120],
  send_delay_max_seconds: ['最长发送延时（秒）', 120],
} as const
type NumericKey = keyof typeof fields
export type Overrides = Partial<Record<NumericKey, number>> & {
  instruction?: string
  mode?: keyof typeof activity
  semantic?: boolean
}

// Keep false and zero: they explicitly disable inherited features and limits.
export function overrides(input?: Overrides): Overrides {
  const keys = ['mode', 'semantic', 'instruction', ...Object.keys(fields)] as (keyof Overrides)[]
  return Object.fromEntries(
    keys.filter((key) => input?.[key] != null && input[key] !== '').map((key) => [key, input![key]]),
  )
}

export function overrideError(p: Overrides = {}) {
  for (const key of Object.keys(fields) as NumericKey[]) {
    const value = p[key]
    if (value === undefined) continue
    const [label, max] = fields[key]
    if (
      !Number.isFinite(value) ||
      value < 0 ||
      value > max ||
      (!key.startsWith('send_delay_') && !Number.isInteger(value))
    )
      return label + '需在 0 至 ' + max + (key.startsWith('send_delay_') ? ' 之间。' : ' 之间，且为整数。')
  }
  if ((p.semantic_low ?? 20) > (p.semantic_high ?? 64))
    return '语义判断下限不能高于上限，默认区间为 20 至 64 分。'
  if (
    p.send_delay_min_seconds != null &&
    p.send_delay_max_seconds != null &&
    p.send_delay_min_seconds > p.send_delay_max_seconds
  )
    return '最短发送延时不能大于最长发送延时。'
  if (Array.from(p.instruction || '').length > 1200) return '本群人格补充最多 1200 个字。'
  return ''
}

export function GroupPolicy({
  value = {},
  onChange,
}: {
  value?: Overrides
  onChange: (policy: Overrides) => void
}) {
  const put = (change: Overrides) => onChange(overrides({ ...value, ...change }))
  const numeric = (key: NumericKey) => {
    const [label, max] = fields[key]
    return (
      <label key={key}>
        {label}
        <input
          className="input"
          type="number"
          min={0}
          max={max}
          step={key.startsWith('send_delay_') ? 'any' : 1}
          placeholder="继承"
          value={value[key] ?? ''}
          onChange={(e) => put({ [key]: e.target.value === '' ? undefined : Number(e.target.value) })}
        />
      </label>
    )
  }
  const followup = (value.followup_seconds ?? 0) > 0
  return (
    <section className="au-custom" aria-label="本群独立策略">
      <div className="au-head">
        <h3>本群独立策略</h3>
        <button type="button" disabled={!Object.keys(value).length} onClick={() => onChange({})}>
          <RotateCcw size={13} />
          恢复继承
        </button>
      </div>
      <small>留空继承原设置。只改这里的参数，不会影响其他群。</small>
      <div className="au-fields">
        <label>
          活跃度
          <select
            className="input"
            aria-label="活跃度"
            value={value.mode ?? ''}
            onChange={(e) => put({ mode: e.target.value as Overrides['mode'] })}
          >
            <option value="">继承</option>
            {Object.entries(activity).map(([id, label]) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        </label>
        {numeric('threshold')}
      </div>
      <label className="au-instruction">
        <span>
          本群人格补充 <small>{Array.from(value.instruction || '').length} / 1200</small>
        </span>
        <textarea
          aria-label="本群人格补充"
          className="input"
          rows={3}
          placeholder="例如，回答交接问题时先说负责人，再说时间和进度。"
          value={value.instruction ?? ''}
          onChange={(e) => put({ instruction: e.target.value })}
        />
      </label>
      <div className="au-advanced">
        <div className="au-head">
          <label htmlFor="au-semantic">
            <Sparkles size={16} />
            语义判断
          </label>
          <select
            id="au-semantic"
            className="input"
            value={value.semantic === undefined ? 'inherit' : String(value.semantic)}
            onChange={(e) =>
              put({ semantic: e.target.value === 'inherit' ? undefined : e.target.value === 'true' })
            }
          >
            <option value="inherit">继承</option>
            <option value="true">开启</option>
            <option value="false">关闭</option>
          </select>
        </div>
        <small>开启后，评分处于指定区间的消息可交给模型判断是否需要接话。默认区间为 20 至 64 分。</small>
        <div className="au-fields">
          {numeric('semantic_low')}
          {numeric('semantic_high')}
        </div>
      </div>
      <div className="au-advanced">
        <div className="au-fields">
          <div>
            <label className="au-check">
              <input
                type="checkbox"
                checked={followup}
                onChange={(e) => put({ followup_seconds: e.target.checked ? 120 : 0 })}
              />
              <MessagesSquare size={16} />
              连续对话
            </label>
            <small>同一成员的追问可跳过最小间隔，仍受次数上限约束。填 0 关闭。</small>
          </div>
          {numeric('followup_seconds')}
        </div>
      </div>
      <details className="au-advanced">
        <summary>
          <Clock3 size={16} />
          回复频率与发送延时
        </summary>
        <small>
          最小间隔与回复次数填 0 关闭相应限制。超过 5 分钟没有互动时，连续回复重新计数。发送延时支持小数。
        </small>
        <div className="au-fields">
          {numeric('min_interval_seconds')}
          {numeric('hourly_limit')}
          {numeric('streak_limit')}
        </div>
        <div className="au-fields">
          {numeric('send_delay_min_seconds')}
          {numeric('send_delay_max_seconds')}
        </div>
      </details>
    </section>
  )
}
