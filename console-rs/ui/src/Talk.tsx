import { useEffect, useState } from 'react'
import { api, pageData, type Notify } from './api'
import {
  Check,
  Clock3,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  UsersRound,
  AlertCircle,
} from 'lucide-react'
import './talk.css'

type Row = Record<string, any>
const presets = [
  ['quiet', '安静', '只在更有把握时发言'],
  ['normal', '正常', '适合日常交流和工作群'],
  ['active', '活跃', '主动参与常见提问'],
  ['wild', '发疯', '降低门槛，适合轻松聊天'],
]
const limits: [string, string, number, number, number?][] = [
  ['min_interval_seconds', '最短间隔（秒）', 0, 86400],
  ['hourly_limit', '每小时上限（次）', 0, 1000],
  ['streak_limit', '连续回复上限（次）', 0, 1000],
]
const delays: [string, string, number, number, number?][] = [
  ['send_delay_min_seconds', '最短等待（秒）', 0, 30, 0.1],
  ['send_delay_max_seconds', '最长等待（秒）', 0, 120, 0.1],
]
const lines = (value: string) => [
  ...new Set(
    value
      .split(/\r?\n/)
      .map((x) => x.trim())
      .filter(Boolean),
  ),
]
const select = (v: Row, keys: string[]) => Object.fromEntries(keys.map((k) => [k, v[k]]))
const modeLimits: typeof limits = [['threshold', '评分门槛', 0, 100], ...limits]
const timing: typeof limits = [['poll_interval_seconds', '轮询间隔（秒）', 1, 300, 0.1], ...delays]
const groupLimits: typeof limits = [
  ['threshold_override', '分群门槛', 0, 100],
  ['meme_probability', '表情技能概率', 0, 1, 0.01],
  ...delays,
]
function editable(config: Row) {
  if (
    !config?.reply_sender ||
    !config.agent ||
    !config.talk_modes?.[config.agent.reply_mode] ||
    presets.some(([k]) => !config.talk_modes[k])
  )
    throw new Error('接话配置不完整，请重新读取。')
  return {
    agent: select(config.agent, ['enabled', 'reply_mode', 'auto_reply_enabled']),
    reply_sender: config.reply_sender,
    talk_modes: config.talk_modes,
    chat_reply_settings: config.chat_reply_settings || {},
  }
}
function validate(config: Row, known: Record<string, string>) {
  function check(values: Row, specs: typeof limits, label: string) {
    for (const [key, name, min, max, decimal] of specs) {
      const value = values[key]
      if (value === undefined || (key === 'threshold_override' && value === null)) continue
      if (!Number.isFinite(value) || value < min || value > max || (!decimal && !Number.isInteger(value)))
        return (
          label + '的' + name + '应为 ' + min + ' 到 ' + max + ' 之间的' + (decimal ? '数值。' : '整数。')
        )
    }
    if (values.send_delay_min_seconds > values.send_delay_max_seconds)
      return label + '的最短等待不能超过最长等待。'
    return ''
  }
  for (const [key, label] of presets) {
    const msg = check(config.talk_modes[key], modeLimits, label + '模式')
    if (msg) return msg
  }
  const sender = check(config.reply_sender, [...timing, ...limits], '运行与频率')
  if (sender) return sender
  for (const [key, values] of Object.entries(config.chat_reply_settings)) {
    const msg = check(values as Row, groupLimits, known[key] || key)
    if (msg) return msg
  }
  return ''
}
const table = [
  ['明确 @ 登录账号', '优先', '优先回应，不受普通消息三项限额约束'],
  ['明确 @ 助手', '+100', '识别到助手别名时回应'],
  ['说到助手别名', '+45', '使用人格设置中的别名'],
  ['破冰或求回应', '+32', '在吗、出来聊、说句话'],
  ['求助与提问', '+30', '怎么、为什么、有没有、问号等'],
  ['向群里征求意见', '+22', '大家觉得、给点建议等'],
  ['上下文相关', '+12', '最近出现相同话题'],
  ['短句且无其他命中', '−20', '减少无意义的插话'],
  ['刷屏或两人私聊', '−10 / −8', '避免打断连续聊天'],
]
function Num({
  spec,
  values,
  onChange,
}: {
  spec: [string, string, number, number, number?]
  values: Row
  onChange: (field: string, val: number) => void
}) {
  const [key, name, min, max, step] = spec
  return (
    <label>
      {name}
      <input
        type="number"
        className="input"
        required
        min={min}
        max={max}
        step={step ? 'any' : 1}
        value={Number.isFinite(values[key]) ? values[key] : values[key] === undefined ? 0 : ''}
        onChange={(e) => onChange(key, e.target.valueAsNumber)}
      />
    </label>
  )
}
export function Talk({ notify }: { notify: Notify }) {
  const [cfg, setCfg] = useState<Row>(),
    [saved, setSaved] = useState(''),
    [busy, setBusy] = useState(false),
    [readingGroups, setReadingGroups] = useState(true),
    [err, setErr] = useState(''),
    [known, setKnown] = useState<Record<string, string>>({}),
    [target, setTarget] = useState(''),
    [members, setMembers] = useState<Row[]>([]),
    [query, setQuery] = useState(''),
    [names, setNames] = useState(''),
    [blocked, setBlocked] = useState(''),
    [tab, setTab] = useState('默认模式')
  const [meme, setMeme] = useState<Row>({})
  function hydrate(obj: Row) {
    const next = editable(obj)
    setMeme(select(obj.skills?.meme_sender || {}, ['probability', 'auto_enabled']))
    setCfg(next)
    setSaved(JSON.stringify(next))
    setNames((next.reply_sender.allowed_chats || []).join('\n'))
    setBlocked('')
  }
  async function load() {
    setBusy(true)
    setErr('')
    try {
      const initial = !cfg && !err
      const directory = Promise.all([
        api('/api/chats?limit=500').catch(() => ({})),
        api('/v1/rules').catch(() => ({})),
      ])
      const status = await pageData('/api/status-lite', !initial)
      hydrate(status.config)
      setBusy(false)
      setReadingGroups(true)
      const [list, index] = await directory
      const chats: Record<string, string> = Object.create(null)
      for (const r of list.chats || [])
        if (r.username && (r.is_group || r.username.endsWith('@chatroom')))
          chats[r.username] = r.display_name || r.username
      for (const r of index.rules || [])
        if (r.chat && !Object.values(chats).includes(r.chat)) chats[r.chat] = r.chat
      for (const id of [
        ...Object.keys(status.config.chat_reply_settings || {}),
        ...Object.keys(status.config.reply_sender.excluded_members_by_chat || {}),
      ])
        chats[id] ??= id
      setKnown(chats)
      setTarget(Object.keys(chats)[0] || '')
    } catch (e: any) {
      setErr(e.message)
    } finally {
      setBusy(false)
      setReadingGroups(false)
    }
  }
  useEffect(() => {
    void load()
  }, [])
  useEffect(() => {
    let active = true
    setMembers([])
    setQuery('')
    if (tab === '群与成员' && target.endsWith('@chatroom'))
      api('/api/chat-members?chat=' + encodeURIComponent(target) + '&limit=1000')
        .then((x) => {
          if (active)
            setMembers((x.members || []).filter((r: Row) => !r.chat_username || r.chat_username === target))
        })
        .catch(() => {
          if (active) notify('暂时无法加载群成员，可手动输入排除名单。', true)
        })
    return () => {
      active = false
    }
  }, [target, tab])
  const tabs = (
    <div className="talk-tabs" role="group" aria-label="全局策略分区">
      {(['默认模式', '运行与频率', '群与成员', '评分说明'] as const).map((v, i) => {
        const Icon = [SlidersHorizontal, Clock3, UsersRound, ShieldCheck][i]
        return (
          <button type="button" key={v} aria-pressed={tab === v} onClick={() => setTab(v)}>
            <Icon size={16} />
            {v}
          </button>
        )
      })}
    </div>
  )
  const scores = tab === '评分说明' && (
    <>
      <h3>
        <ShieldCheck size={17} /> 消息如何判定
      </h3>
      <p>
        明确 @
        本人优先，跳过主动和被动两类限频。同一成员在时限内继续向助手提问时使用被动回复限额，换话题能否继续跟进取决于本群设置。向全群求助按主动接话处理，转问其他人则跳过。开启语义判断后，模型可核对评分区间内的普通消息和已启用的含蓄追问。
      </p>
      <div className="talk-scores">
        {table.map(([n, score, h]) => (
          <div key={n}>
            <strong>{n}</strong>
            <b>{score}</b>
            <small>{h}</small>
          </div>
        ))}
      </div>
      <a href="#automation?view=simulate">在目标群模拟判定 →</a>
    </>
  )
  if (!cfg)
    return (
      <div className="talk-page">
        <section className="panel talk-section">
          <h3>全群默认值</h3>
          {tabs}
          {tab === '评分说明' ? (
            scores
          ) : (
            <p role="status">
              {err || '正在核对' + tab + '…'}
              {err && (
                <button className="btn" onClick={load}>
                  重新加载
                </button>
              )}
            </p>
          )}
        </section>
      </div>
    )
  const sender = cfg.reply_sender,
    agent = cfg.agent,
    mode = agent.reply_mode,
    modes = cfg.talk_modes,
    overrides = cfg.chat_reply_settings || {}
  const exclusions = sender.excluded_members_by_chat || {}
  const selected = Array.isArray(exclusions[target]) ? exclusions[target] : []
  const group = {
    enabled: true,
    use_global: true,
    reply_mode: mode,
    meme_probability: meme.probability ?? 0,
    meme_auto_enabled: meme.auto_enabled !== false,
    send_delay_min_seconds: sender.send_delay_min_seconds,
    send_delay_max_seconds: sender.send_delay_max_seconds,
    ...(Object.hasOwn(overrides, target) ? overrides[target] : {}),
  }
  const patch = (section: string, values: Row) =>
    setCfg({ ...cfg, [section]: { ...cfg[section], ...values } })
  const updateSender = (key: string, value: any) => patch('reply_sender', { [key]: value })
  const updateGroup = (key: string, value: any) =>
    patch('chat_reply_settings', { [target]: { ...group, [key]: value } })
  const updateExcluded = (values: string[]) => {
    const unique = [...new Set(values)]
    if (unique.length > 1000) {
      notify('每群最多排除 1000 名成员。', true)
      return
    }
    const next = { ...exclusions }
    if (unique.length) next[target] = unique
    else delete next[target]
    updateSender('excluded_members_by_chat', next)
  }
  const dirty = JSON.stringify(cfg) !== saved || names !== (sender.allowed_chats || []).join('\n')
  const invalid = validate(cfg, known)
  async function save(e: React.FormEvent) {
    e.preventDefault()
    if (!cfg || busy || readingGroups || invalid || (!dirty && !sender.enabled)) return
    const values = structuredClone(cfg)
    values.reply_sender.allowed_chats = lines(names)
    if (sender.enabled) {
      if (!window.confirm('保存后将停用原自动发送进程，由工作台群规则负责发送。继续吗？')) return
    }
    values.reply_sender.enabled = false
    setBusy(true)
    setErr('')
    try {
      const current = (await api('/api/status-lite')).config
      if (JSON.stringify(editable(current)) !== saved) throw new Error('配置已在别处更改，请刷新后重新核对。')
      const res = await api('/api/config', { ...values, _save_source: 'talk' })
      hydrate(res.config)
      notify('全局接话设置已保存')
    } catch (e: any) {
      setErr(e.message)
    } finally {
      setBusy(false)
    }
  }
  return (
    <form onSubmit={save}>
      <fieldset className="talk-page" disabled={busy}>
        <div className="panel talk-section">
          <div className="talk-top">
            <div>
              <h3>全群默认值{dirty && <small className="talk-dirty">有未保存修改</small>}</h3>
              <p>群内单独设置优先。保存策略会更新所有分区，从下一条消息生效。</p>
            </div>
            <div className="inline">
              <button
                type="button"
                disabled={busy || readingGroups}
                className="btn"
                onClick={() => {
                  if (!dirty || confirm('放弃本页未保存的更改并刷新？')) void load()
                }}
              >
                <RefreshCw size={15} />
                刷新
              </button>
              <button
                className="btn primary"
                disabled={busy || readingGroups || !!invalid || (!dirty && !sender.enabled)}
              >
                <Check size={16} />
                {busy ? '处理中…' : '保存策略'}
              </button>
            </div>
          </div>
          {(invalid || err) && (
            <p className="talk-warning" role="alert">
              <AlertCircle size={16} />
              {invalid || err}
            </p>
          )}
          {sender.enabled && (
            <p className="talk-warning">检测到其他发送进程。保存后将关闭它，避免重复接话。</p>
          )}
          {tabs}
          {tab === '默认模式' && (
            <>
              <div className="talk-modes">
                {presets.map(([k, label, hint]) => (
                  <button
                    type="button"
                    key={k}
                    aria-pressed={mode === k}
                    onClick={() => patch('agent', { reply_mode: k })}
                  >
                    <span>
                      {label}
                      <b>{modes[k]?.threshold} 分</b>
                    </span>
                    <small>{hint}</small>
                  </button>
                ))}
              </div>
              <div className="talk-grid">
                {modeLimits.map((spec) => (
                  <Num
                    key={spec[0]}
                    spec={spec}
                    values={modes[mode]}
                    onChange={(k, v) => patch('talk_modes', { [mode]: { ...modes[mode], [k]: v } })}
                  />
                ))}
              </div>
              <p>
                间隔和次数仅限制主动接话，填 0 表示不限。明确 @
                本人时优先回复，维护暂停、成员排除及防重复检查仍生效。
              </p>
              <div className="talk-options">
                {[
                  ['enabled', '启用助手'],
                  ['auto_reply_enabled', '允许普通消息参与评分'],
                  ['maintenance_paused', '维护暂停'],
                ].map(([k, t]) => (
                  <label key={k}>
                    <input
                      type="checkbox"
                      checked={!!(k === 'maintenance_paused' ? sender : agent)[k]}
                      onChange={(e) =>
                        k === 'maintenance_paused'
                          ? updateSender(k, e.target.checked)
                          : patch('agent', { [k]: e.target.checked })
                      }
                    />
                    {t}
                  </label>
                ))}
              </div>
              <p>
                关闭普通消息后仍可回应点名。维护暂停对两类规则均生效。去 <a href="#automation">自动接话</a>{' '}
                选择逐群发送方式或全部停止。
              </p>
            </>
          )}
          {tab === '运行与频率' && (
            <>
              <h3>检查和投递</h3>
              <div className="talk-grid">
                {timing.map((spec) => (
                  <Num key={spec[0]} spec={spec} values={sender} onChange={updateSender} />
                ))}
              </div>
              <h3>主动接话的通用限额</h3>
              <p>
                和模式参数同时生效时取较严格的数值。被动回复单独计数。可在 <a href="#automation">自动接话</a>{' '}
                为各群设置两组限额、任务跟进、连发合并、时间衰减和说话风格。
              </p>
              <div className="talk-grid">
                {limits.map((spec) => (
                  <Num key={spec[0]} spec={spec} values={sender} onChange={updateSender} />
                ))}
              </div>
            </>
          )}
          {tab === '群与成员' && readingGroups && <p role="status">正在核对可配置的群组…</p>}
          {tab === '群与成员' && !readingGroups && (
            <>
              <details className="talk-allowed">
                <summary>
                  允许接话的群
                  <small>{lines(names).length ? `已列出 ${lines(names).length} 个群` : '未额外限制'}</small>
                </summary>
                <label>
                  每行一个完整群名或群 ID
                  <textarea
                    className="input"
                    value={names}
                    onChange={(e) => setNames(e.target.value)}
                    placeholder="留空时不额外限制已启用的群"
                    rows={3}
                  />
                </label>
                <p>名单和已启用的分群配置合并生效。仅监听在「自动接话」中启用的群。</p>
              </details>
              <div className="talk-top">
                <h3>分群偏好与排除成员</h3>
                <select
                  className="input"
                  aria-label="管理目标群"
                  value={target}
                  onChange={(e) => {
                    setTarget(e.target.value)
                    setBlocked('')
                  }}
                >
                  {Object.entries(known).map(([id, label]) => (
                    <option value={id} key={id}>
                      {label}
                    </option>
                  ))}
                </select>
              </div>
              {target ? (
                <>
                  <div className="talk-options">
                    {[
                      ['enabled', '允许普通接话'],
                      ['use_global', '继承默认评分'],
                      ['meme_auto_enabled', '允许自动表情技能'],
                    ].map(([k, v]) => (
                      <label key={k}>
                        <input
                          type="checkbox"
                          checked={!!group[k]}
                          onChange={(e) => updateGroup(k, e.target.checked)}
                        />
                        {v}
                      </label>
                    ))}
                  </div>
                  {!group.use_global && (
                    <div className="talk-grid">
                      <label>
                        分群模式
                        <select
                          className="input"
                          value={group.reply_mode}
                          onChange={(e) => updateGroup('reply_mode', e.target.value)}
                        >
                          {presets.map(([k, v]) => (
                            <option value={k} key={k}>
                              {v}
                            </option>
                          ))}
                        </select>
                      </label>
                      <label>
                        分群门槛
                        <input
                          type="number"
                          className="input"
                          min={0}
                          max={100}
                          step={1}
                          placeholder={'沿用 ' + modes[group.reply_mode]?.threshold + ' 分'}
                          value={group.threshold_override ?? ''}
                          onChange={(e) =>
                            updateGroup(
                              'threshold_override',
                              e.target.value === '' ? null : e.target.valueAsNumber,
                            )
                          }
                        />
                      </label>
                      <Num
                        spec={['meme_probability', '表情技能概率（0 到 1）', 0, 1, 0.01]}
                        values={group}
                        onChange={updateGroup}
                      />
                      {delays.map((spec) => (
                        <Num key={spec[0]} spec={spec} values={group} onChange={updateGroup} />
                      ))}
                    </div>
                  )}
                  <p>
                    这些是群的基础偏好。工作台中逐群覆盖的参数优先。表情技能由扩展管理，文字接话不会自行发送图片。
                  </p>
                  <h3>排除成员</h3>
                  <p>
                    排除优先于 @。有排除名单时若无法核对身份，将暂停回复该发言者。{' '}
                    <a href={'#groups?chat=' + encodeURIComponent(known[target] || target)}>查看该群名单 →</a>
                  </p>
                  <div className="talk-options talk-excluded">
                    {selected.map((id: string) => (
                      <button
                        className="btn"
                        key={id}
                        type="button"
                        onClick={() => updateExcluded(selected.filter((x: string) => x !== id))}
                      >
                        {id} ×
                      </button>
                    ))}
                  </div>
                  <div className="inline">
                    <input
                      className="input"
                      placeholder="完整成员名或 ID"
                      aria-label="排除成员名或 ID"
                      onKeyDown={(e) => {
                        if (e.key !== 'Enter' || e.nativeEvent.isComposing) return
                        e.preventDefault()
                        if (blocked.trim()) {
                          updateExcluded([...selected, blocked.trim()])
                          setBlocked('')
                        }
                      }}
                      value={blocked}
                      onChange={(e) => setBlocked(e.target.value)}
                    />
                    <button
                      type="button"
                      className="btn"
                      disabled={!blocked.trim()}
                      onClick={() => {
                        updateExcluded([...selected, blocked.trim()])
                        setBlocked('')
                      }}
                    >
                      加入排除
                    </button>
                  </div>
                  {!!members.length && (
                    <>
                      <input
                        type="search"
                        className="input"
                        value={query}
                        placeholder="在已同步成员中查找"
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') e.preventDefault()
                        }}
                        onChange={(e) => setQuery(e.target.value)}
                      />
                      <div className="talk-member-list">
                        {members
                          .filter((x) => JSON.stringify(x).toLowerCase().includes(query.toLowerCase()))
                          .map((x) => {
                            const key = x.member_username || x.username
                            return key ? (
                              <label key={key}>
                                <input
                                  type="checkbox"
                                  checked={selected.includes(key)}
                                  onChange={(e) =>
                                    updateExcluded(
                                      e.target.checked
                                        ? [...selected, key]
                                        : selected.filter((v: string) => v !== key),
                                    )
                                  }
                                />
                                {x.group_nickname || x.nickname || x.display_name || key}
                              </label>
                            ) : null
                          })}
                      </div>
                    </>
                  )}
                </>
              ) : (
                <p>没有可配置的群。先在自动接话中添加已打开的群。</p>
              )}
            </>
          )}
          {scores}
        </div>
      </fieldset>
    </form>
  )
}
