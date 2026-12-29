import './skill-health.css'
export type Readiness = {
  state: 'disabled' | 'blocked' | 'unverified' | 'failed' | 'verified'
  reason: string
  automatic: boolean
  usage: string
}
const labels = { verified: '已验证', failed: '运行失败', unverified: '待验证', disabled: '已关闭', blocked: '待配置' }
export function healthLabel(state?: Readiness) {
  return state ? labels[state.state] || '待验证' : '待验证'
}
export function SkillHealth({ value, compact }: { value?: Readiness; compact?: boolean }) {
  if (!value) return null
  return (
    <div className={'skill-health ' + value.state + (compact ? ' compact' : '')}>
      <div><b>{healthLabel(value)}</b> {value.reason}</div>
      {value.usage && <div>{value.automatic ? '可自动触发' : '自动触发未开启'} · {value.usage}</div>}
    </div>
  )
}
