import { useEffect, useRef, useState } from 'react'
import {
  ArrowUpRight,
  BookOpen,
  Brain,
  ChevronRight,
  CircleAlert,
  Database,
  Globe,
  Images,
  MessageCircleMore,
  Newspaper,
  Puzzle,
  RefreshCw,
  ScanLine,
  Search,
  Smile,
  UserRound,
} from 'lucide-react'
import { api, pageData, timeLabel } from './api'
import './tools.css'

import { SkillHealth, type Readiness } from './SkillHealth'
type Skill = {
  readiness?: Readiness
  skill_id: string
  name: string
  description: string
  enabled: boolean
  source: string
  permissions: string[]
}
type SkillRun = { skill_id: string; status: string; created_at: string }
type Registry = { skills: Skill[]; runs: SkillRun[] }
type DbReport = {
  total_size: string
  databases: { tables: { table: string; rows: number }[] }[]
}
type Metadata = { name: string; icon: typeof Puzzle; summary: string }
const builtins = new Map<string, Metadata>([
  [
    'image-understanding',
    { name: '图片理解', icon: ScanLine, summary: '用本地 OCR 读文字，或使用已配置的视觉模型分析画面。' },
  ],
  [
    'official-account-reader',
    { name: '公众号文章', icon: Newspaper, summary: '读取可访问的公众号链接，或在本地摘录粘贴的正文。' },
  ],
  ['meme-sender', { name: '表情回复', icon: Smile, summary: '可在线选图或本地生成。群内跟图需先确认文字回复。' }],
  [
    'web-search',
    { name: '联网搜索', icon: Globe, summary: '用必应或 Tavily 检索公开关键词，可单独开启群内搜索。' },
  ],
])
const permissions = new Map([
  ['read_messages', '读消息'],
  ['network', '联网'],
  ['llm', '模型'],
  ['send_text', '发文字'],
  ['send_image', '发图片'],
  ['script_exec', '执行脚本'],
])
const editors = [
  { id: 'persona', name: '人格设置', icon: UserRound, text: '调整身份、语气和表达边界' },
  { id: 'talk', name: '接话策略', icon: MessageCircleMore, text: '调整默认评分、延时和成员排除' },
  { id: 'test', name: '话术测试', icon: BookOpen, text: '试运行模型，查看回答效果' },
  { id: 'memory', name: '群记忆', icon: Brain, text: '查看人物、事实与关系图谱' },
  { id: 'database', name: '记忆数据库', icon: Database, text: '按群导入、备份和管理数据' },
  { id: 'photos', name: '照片库', icon: Images, text: '查看图片解析和失败任务' },
]
function entry(skill: Skill): Metadata {
  return (
    (skill.source === 'builtin' && builtins.get(skill.skill_id)) || {
      icon: Puzzle,
      name: skill.name || skill.skill_id,
      summary: skill.description || '可在技能管理中查看详细配置。',
    }
  )
}

// Keep only the identifying and display fields needed here. The compatibility
// API also supplies potentially large skill configurations and run details.
function project({ skills, runs }: Registry): Registry {
  if (!Array.isArray(skills)) throw new Error('无法识别技能列表')
  return {
    skills: skills.map(({ skill_id, name, description, enabled, source, permissions, readiness }) => ({
      readiness,
      skill_id,
      name,
      description,
      enabled,
      source,
      permissions: Array.isArray(permissions) ? permissions.filter((x) => typeof x === 'string') : [],
    })),
    runs: (runs ?? []).map(({ skill_id, status, created_at }) => ({ skill_id, status, created_at })),
  }
}

function summaries(report: DbReport) {
  const counts = new Map(report.databases.flatMap((db) => db.tables).map((t) => [t.table, t.rows]))
  const count = (key: string, unit: string) => {
    const n = counts.get(key)
    return Number.isInteger(n) ? n!.toLocaleString('zh-CN') + ' ' + unit : ''
  }
  return new Map([
    ['memory', count('ai_facts', '条事实')],
    ['database', report.total_size],
    ['photos', count('message_media', '条媒体索引')],
    ['persona', count('ai_people_profiles', '份画像')],
  ])
}

export function Tools() {
  const [registry, setRegistry] = useState<Registry>()
  const [metrics, setMetrics] = useState(new Map<string, string>())
  const [filter, setFilter] = useState('')
  const [query, setQuery] = useState('')
  const [busy, setBusy] = useState('loading')
  const [message, setMessage] = useState({ text: '', error: false })
  const [refresh, setRefresh] = useState(0)
  const updating = useRef(false)

  useEffect(() => {
    let current = true
    setBusy('loading')
    setMessage({ text: '', error: false })
    // Independent queries: a missing archive shouldn't hide the skill controls.
    api<DbReport>('/api/memory/databases')
      .then(summaries)
      .then((result) => {
        if (current) setMetrics(result)
      })
      .catch(() => {
        if (current) setMetrics(new Map())
      })
    pageData<Registry>('/api/skills', refresh > 0)
      .then(project)
      .then((data) => {
        if (current) setRegistry(data)
      })
      .catch((err) => {
        if (!current) return
        setRegistry(undefined)
        setMessage({ text: err instanceof Error ? err.message : '技能列表暂时不可用', error: true })
      })
      .finally(() => {
        if (current) setBusy('')
      })
    return () => {
      current = false
    }
  }, [refresh])

  async function toggle(skill: Skill) {
    if (busy || updating.current) return
    updating.current = true
    setBusy(skill.skill_id)
    const enabled = !skill.enabled
    const name = entry(skill).name
    setMessage({ text: '正在更新' + name + '…', error: false })
    try {
      const result = await api<{ skill: Skill }>('/api/skills/enable', { skill_id: skill.skill_id, enabled })
      if (result.skill?.skill_id !== skill.skill_id || result.skill.enabled !== enabled) {
        throw new Error('未能核对技能状态，请刷新列表。')
      }
      setRegistry(
        (old) =>
          old && {
            ...old,
            skills: old.skills.map((s) => (s.skill_id === skill.skill_id ? { ...s, enabled, readiness:result.skill.readiness } : s)),
          },
      )
      setMessage({ text: name + (enabled ? '已启用' : '已停用'), error: false })
    } catch (err) {
      setMessage({ text: err instanceof Error ? err.message : '更新失败，请刷新核对。', error: true })
    } finally {
      updating.current = false
      setBusy('')
    }
  }

  const skills = registry?.skills ?? []
  const visible = skills.filter((s) => {
    if (filter && (filter === 'enabled') !== s.enabled) return false
    return [s.name, s.skill_id, entry(s).name, entry(s).summary]
      .join(' ')
      .toLowerCase()
      .includes(query.trim().toLowerCase())
  })
  return (
    <div className="tools-workspace">
      <section className="panel tools-panel" aria-label="技能列表">
        <div className="tools-section">
          <div>
            <h3>技能</h3>
            {registry && (
              <span>
                已启用 {skills.filter((s) => s.enabled).length} / {skills.length} · 已验证 {skills.filter(s=>s.readiness?.state==='verified').length}
              </span>
            )}
          </div>
          <div>
            <button
              className="btn"
              title="刷新技能与摘要"
              aria-label="刷新技能与摘要"
              disabled={!!busy}
              onClick={() => setRefresh((n) => n + 1)}
            >
              <RefreshCw size={15} />
            </button>
            <a className="btn" href="#skills">
              配置与导入
              <ArrowUpRight size={15} />
            </a>
          </div>
        </div>
        <div className="tools-options">
          <label className="tools-search">
            <Search size={16} />
            <input
              type="search"
              className="input"
              aria-label="搜索技能"
              placeholder="搜索技能"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
          <select
            className="input"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            aria-label="按启用状态筛选"
          >
            <option value="">全部状态</option>
            <option value="enabled">已启用</option>
            <option value="disabled">已停用</option>
          </select>
          <span className={message.error ? 'tools-error' : ''} role="status">
            {message.error && <CircleAlert size={15} />}
            {message.text}
          </span>
        </div>
        {visible.length > 0 ? (
          <div className="tools-skills">
            {visible.map((skill) => {
              const { name, icon: Icon, summary } = entry(skill)
              const last = registry?.runs.find((r) => r.skill_id === skill.skill_id)
              return (
                <article className="tools-skill" key={skill.skill_id}>
                  <span className="tools-icon">
                    <Icon size={20} />
                  </span>
                  <div className="tools-description">
                    <strong><a href={'#skills?skill='+encodeURIComponent(skill.skill_id)} title={'配置和测试'+name}>{name}</a></strong>
                    <span>{skill.source === 'builtin' ? '内置' : '导入'}</span>
                    <p>{summary}</p>
                    <SkillHealth value={skill.readiness} compact />
                    <div className="tools-rights">
                      {skill.permissions.map((p) => (
                        <span key={p}>{permissions.get(p) || p}</span>
                      ))}
                    </div>
                    {last && (
                      <small>
                        最近运行 {timeLabel(last.created_at)} ·{' '}
                        {last.status === 'failed' ? '失败' : last.status === 'success' ? '成功' : last.status}
                      </small>
                    )}
                  </div>
                  <label className="tools-enable">
                    <input
                      type="checkbox"
                      role="switch"
                      aria-label={name}
                      disabled={!!busy}
                      checked={skill.enabled}
                      onChange={() => void toggle(skill)}
                    />
                    <span>{busy === skill.skill_id ? '保存中' : skill.enabled ? '已启用' : '未启用'}</span>
                  </label>
                </article>
              )
            })}
          </div>
        ) : (
          <div className="tools-empty">
            {busy ? (
              '正在读取技能…'
            ) : !registry ? (
              <button className="btn" onClick={() => setRefresh((n) => n + 1)}>
                重新读取
              </button>
            ) : !skills.length ? (
              '暂未安装技能'
            ) : (
              <>
                没有匹配的技能
                <button
                  className="btn"
                  onClick={() => {
                    setQuery('')
                    setFilter('')
                  }}
                >
                  清除筛选
                </button>
              </>
            )}
          </div>
        )}
        <p className="tools-note">
          开关控制技能是否可用。自动触发条件、发送权限和模型参数在「配置与导入」中管理。
        </p>
      </section>
      <section className="panel tools-panel" aria-label="管理工具">
        <div className="tools-section">
          <div>
            <h3>管理工具</h3>
            <span>接话、记忆与媒体</span>
          </div>
        </div>
        <div className="tools-links">
          {editors.map(({ id, name, text, icon: Icon }) => (
            <a key={id} href={'#' + id}>
              <Icon size={19} />
              <div>
                <strong>{name}</strong>
                {metrics.get(id) && <span>{metrics.get(id)}</span>}
                <p>{text}</p>
              </div>
              <ChevronRight size={15} />
            </a>
          ))}
        </div>
      </section>
    </div>
  )
}
