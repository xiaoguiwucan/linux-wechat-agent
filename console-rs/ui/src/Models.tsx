import { useEffect, useRef, useState } from 'react'
import type { FormEvent } from 'react'
import {
  Check,
  ChevronDown,
  CircleAlert,
  Clock3,
  Copy,
  Cpu,
  FlaskConical,
  KeyRound,
  LoaderCircle,
  MessageSquareText,
  Orbit,
  Play,
  Plus,
  RefreshCw,
  SlidersHorizontal,
  Waves,
} from 'lucide-react'
import { api } from './api'
import './models.css'

type Profile = {
  id: string
  name: string
  model: string
  base_url: string
  active: boolean
  configured: boolean
  temperature: number
  context_window: number
  max_tokens: number
  timeout_seconds: number
  health_check_enabled: boolean
  health_check_interval_seconds: number
}
type Catalog = { profiles: Profile[]; active_id: string }
type Completion = {
  text: string
  model: string
  elapsed_ms: number
  usage?: { total_tokens?: number | null }
}

const examples = [
  ['连通测试', '请用一句简短的中文回复，确认模型可以正常工作。'],
  ['润色通知', '请把这句话改成清楚、友好的群通知。明天早上九点交接值班，大家别忘了带好记录。'],
  ['提取待办', '请提取两条待办，分别写明时间和事项。今天下班前核对排班，明天上午十点前更新交接表。'],
]

function formFor(p?: Profile) {
  return {
    name: p?.name ?? '',
    model: p?.model ?? '',
    base_url: p?.base_url ?? '',
    api_key: '',
    temperature: String(p?.temperature ?? 0.4),
    context_window: String(p?.context_window ?? 1_000_000),
    max_tokens: String(p?.max_tokens ?? 512),
    timeout_seconds: String(p?.timeout_seconds ?? 30),
    health_check_enabled: p?.health_check_enabled ?? false,
    health_check_interval_seconds: String(p?.health_check_interval_seconds ?? 120),
  }
}
type Draft = ReturnType<typeof formFor>
const message = (error: unknown) => (error instanceof Error ? error.message : '操作失败，请稍后再试')
const label = (p: Profile) => p.name || p.model

function ModelIcon({ model }: { model: string }) {
  const deepseek = /deepseek/i.test(model)
  const Icon = deepseek ? Waves : Orbit
  return (
    <span className={deepseek ? 'mc-icon blue' : 'mc-icon'}>
      <Icon size={21} />
    </span>
  )
}

export function Models({ onChange }: { onChange: () => void }) {
  const [catalog, setCatalog] = useState<Catalog>()
  const [selected, setSelected] = useState('')
  const [draft, setDraft] = useState(formFor())
  const [busy, setBusy] = useState<'loading' | 'saving' | 'testing' | 'switching' | ''>('loading')
  const [error, setError] = useState('')
  const [notice, setNotice] = useState('')
  const [prompt, setPrompt] = useState(examples[0][1])
  const [response, setResponse] = useState<Completion>()
  const [testError, setTestError] = useState('')
  const [copied, setCopied] = useState('')
  const [reload, setReload] = useState(0)
  const form = useRef<HTMLFormElement>(null)
  const current = catalog?.profiles.find((p) => p.id === selected)
  const active = catalog?.profiles.find((p) => p.id === catalog.active_id)
  const dirty = JSON.stringify(draft) !== JSON.stringify(formFor(current))
  const blockTest = !current || dirty ? '请先保存模型配置' : !current.configured ? '请先填写并保存密钥' : ''

  function resetTest() {
    setResponse(undefined)
    setTestError('')
    setCopied('')
  }
  function select(p?: Profile) {
    setSelected(p?.id ?? '')
    setDraft(formFor(p))
    setError('')
    setNotice('')
    resetTest()
  }
  useEffect(() => {
    let live = true
    setBusy('loading')
    setError('')
    api<Catalog>('/v1/models')
      .then((data) => {
        if (!live) return
        setCatalog(data)
        select(data.profiles.find((p) => p.id === data.active_id) ?? data.profiles[0])
      })
      .catch((e) => {
        if (live) setError(message(e))
      })
      .finally(() => {
        if (live) setBusy('')
      })
    return () => {
      live = false
    }
  }, [reload])

  function edit(p?: Profile) {
    if (busy || selected === p?.id) return
    if (dirty) {
      setError('有未保存的修改，请先保存或取消编辑。')
      return
    }
    select(p)
    if (!p) requestAnimationFrame(() => form.current?.querySelector('input')?.focus())
  }
  function update<K extends keyof Draft>(key: K, value: Draft[K]) {
    setDraft((prev) => ({ ...prev, [key]: value }))
    setError('')
    setNotice('')
    resetTest()
  }
  async function persist(activate?: Profile) {
    if (busy || !catalog || (activate && dirty)) return
    setBusy(activate ? 'switching' : 'saving')
    setError('')
    setNotice('')
    const profile = {
      ...draft,
      id: current?.id,
      name: draft.name.trim(),
      model: draft.model.trim(),
      temperature: Number(draft.temperature),
      context_window: Number(draft.context_window),
      max_tokens: Number(draft.max_tokens),
      timeout_seconds: Number(draft.timeout_seconds),
      health_check_interval_seconds: Number(draft.health_check_interval_seconds),
    }
    try {
      const data = await api<Catalog>('/v1/models', activate ? { active_id: activate.id } : { profile })
      const id = activate?.id ?? current?.id
      const saved = data.profiles.find((p) =>
        id ? p.id === id : !catalog.profiles.some((old) => old.id === p.id),
      )
      setCatalog(data)
      select(saved ?? data.profiles.find((p) => p.id === data.active_id))
      setNotice(activate ? '已切换当前模型' : '配置已保存')
      onChange()
    } catch (e) {
      setError(message(e))
    } finally {
      setBusy('')
    }
  }
  function submit(e: FormEvent) {
    e.preventDefault()
    if (dirty) void persist()
  }
  async function test() {
    if (busy || blockTest || !current || !prompt.trim()) return
    setBusy('testing')
    resetTest()
    try {
      setResponse(await api<Completion>('/v1/generate', { profile_id: current.id, prompt: prompt.trim() }))
    } catch (e) {
      setTestError(message(e))
    } finally {
      setBusy('')
    }
  }
  async function copy() {
    if (!response) return
    try {
      await navigator.clipboard.writeText(response.text)
      setCopied('已复制')
    } catch {
      setCopied('请选中文本复制')
    }
  }
  if (!catalog)
    return (
      <div className="panel mc-loading" role="status">
        {busy ? (
          <>
            <LoaderCircle className="mc-spin" size={17} /> 正在读取模型配置…
          </>
        ) : (
          <>
            <CircleAlert size={17} /> {error}
            <button className="btn" onClick={() => setReload((r) => r + 1)}>
              <RefreshCw size={15} />
              重新加载
            </button>
          </>
        )}
      </div>
    )

  const param = (
    field: keyof Pick<
      Draft,
      'context_window' | 'max_tokens' | 'timeout_seconds' | 'health_check_interval_seconds'
    >,
    title: string,
    min: number,
    max: number,
    disabled = false,
  ) => (
    <label>
      {title}
      <input
        className="input"
        type="number"
        min={min}
        max={max}
        required
        value={draft[field]}
        disabled={disabled}
        onChange={(e) => update(field, e.target.value)}
      />
    </label>
  )

  return (
    <div className="mc-root">
      <div className="mc-grid">
        <div className="mc-left">
          <section className="panel mc-panel" aria-label="模型列表">
            <div className="mc-head">
              <h3>
                模型列表 <span className="mc-count">{catalog.profiles.length}</span>
              </h3>
              <button className="btn" disabled={!!busy || !current} onClick={() => edit()}>
                <Plus size={16} />
                添加模型
              </button>
            </div>
            <div className="mc-list">
              {catalog.profiles.map((p) => (
                <div className="mc-row" key={p.id} data-selected={selected === p.id}>
                  <button
                    className="mc-select"
                    disabled={!!busy}
                    onClick={() => edit(p)}
                    aria-pressed={selected === p.id}
                    title={'编辑 ' + label(p)}
                  >
                    <ModelIcon model={p.model} />
                    <span className="mc-name">
                      <strong>{label(p)}</strong>
                      <small>{p.model}</small>
                    </span>
                  </button>
                  {p.active ? (
                    <span className="mc-active">
                      <Check size={14} />
                      当前模型
                    </span>
                  ) : p.configured ? (
                    <button
                      className="btn mc-activate"
                      disabled={!!busy || dirty}
                      aria-label={'启用 ' + label(p)}
                      onClick={() => persist(p)}
                    >
                      设为当前
                    </button>
                  ) : (
                    <span className="mc-missing">缺少密钥</span>
                  )}
                </div>
              ))}
            </div>
          </section>

          <form className="panel mc-panel mc-form" ref={form} onSubmit={submit} autoComplete="off">
            <div className="mc-head">
              <h3>{current ? '连接配置' : '添加模型'}</h3>
              <span className="mc-protocol">OpenAI 兼容接口</span>
            </div>
            <fieldset disabled={!!busy}>
              <div className="mc-fields">
                <label>
                  配置名称
                  <input
                    className="input"
                    value={draft.name}
                    required
                    maxLength={80}
                    onChange={(e) => update('name', e.target.value)}
                    placeholder="例如 深度求索"
                  />
                </label>
                <label>
                  模型 ID
                  <input
                    className="input"
                    value={draft.model}
                    required
                    maxLength={200}
                    spellCheck={false}
                    onChange={(e) => update('model', e.target.value)}
                    placeholder="deepseek-chat"
                  />
                </label>
                <label className="mc-wide">
                  API 基础地址
                  <input
                    className="input"
                    type="url"
                    value={draft.base_url}
                    required
                    spellCheck={false}
                    onChange={(e) => update('base_url', e.target.value)}
                    placeholder="https://api.example.com/v1"
                  />
                </label>
                <label className="mc-wide">
                  API 密钥
                  <span className="mc-key">
                    <KeyRound size={15} />
                    <input
                      type="password"
                      className="input"
                      autoComplete="new-password"
                      value={draft.api_key}
                      placeholder={current?.configured ? '已配置，留空保留原密钥' : '输入模型服务提供的密钥'}
                      onChange={(e) => update('api_key', e.target.value)}
                    />
                  </span>
                </label>
              </div>
              <details className="mc-advanced">
                <summary>
                  <SlidersHorizontal size={15} />
                  高级参数
                  <ChevronDown size={16} />
                </summary>
                <div className="mc-fields">
                  <label className="mc-wide">
                    <span className="mc-temp">
                      回复随机性 <output>{Number(draft.temperature).toFixed(2)}</output>
                    </span>
                    <input
                      type="range"
                      min="0"
                      max="2"
                      step="0.01"
                      value={draft.temperature}
                      onChange={(e) => update('temperature', e.target.value)}
                    />
                  </label>
                  {param('context_window', '上下文窗口', 4096, 2_000_000)}
                  {param('max_tokens', '最大输出 Token', 16, 8192)}
                  {param('timeout_seconds', '请求超时（秒）', 3, 120)}
                  {param(
                    'health_check_interval_seconds',
                    '检查间隔（秒）',
                    15,
                    3600,
                    !draft.health_check_enabled,
                  )}
                  <label className="mc-wide mc-health">
                    <input
                      type="checkbox"
                      checked={draft.health_check_enabled}
                      onChange={(e) => update('health_check_enabled', e.target.checked)}
                    />
                    定时检查连接，会消耗模型额度
                  </label>
                </div>
              </details>
            </fieldset>
            {error && (
              <div role="alert" className="mc-error">
                <CircleAlert size={16} />
                {error}
              </div>
            )}
            <div className="mc-actions">
              <span role="status">{notice || (dirty && '尚未保存')}</span>
              <button
                className="btn"
                type="button"
                disabled={!!busy || (!!current && !dirty)}
                onClick={() => select(current ?? active)}
              >
                取消
              </button>
              <button className="btn primary" type="submit" disabled={!!busy || !dirty}>
                {busy === 'saving' && <LoaderCircle className="mc-spin" size={15} />}保存配置
              </button>
            </div>
          </form>
        </div>

        <section className="panel mc-panel mc-console" aria-label="模型调试台">
          <div className="mc-head">
            <h3>
              <FlaskConical size={18} />
              调试台
            </h3>
            <span className="mc-protocol">仅调用模型，不发送到微信</span>
          </div>
          <div className="mc-target">
            <Cpu size={15} />
            <span>{current ? label(current) : '新模型'}</span>
            {current && !current.active && <small>本次单独测试</small>}
          </div>
          <label htmlFor="mc-prompt" className="mc-prompt-label">
            测试内容
          </label>
          <div className="mc-examples">
            {examples.map(([name, text]) => (
              <button
                key={name}
                type="button"
                disabled={!!busy}
                aria-pressed={prompt === text}
                onClick={() => {
                  setPrompt(text)
                  resetTest()
                }}
              >
                {name}
              </button>
            ))}
          </div>
          <textarea
            className="input mc-prompt"
            id="mc-prompt"
            rows={5}
            value={prompt}
            maxLength={8000}
            disabled={busy === 'testing'}
            placeholder="输入你想测试的内容…"
            onChange={(e) => {
              setPrompt(e.target.value)
              resetTest()
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && (e.ctrlKey || e.metaKey) && !e.nativeEvent.isComposing) {
                e.preventDefault()
                void test()
              }
            }}
          />
          <div className="mc-actions">
            <small>{blockTest || 'Ctrl + Enter'}</small>
            <button
              className="btn primary"
              type="button"
              disabled={!!busy || !!blockTest || !prompt.trim()}
              onClick={test}
            >
              {busy === 'testing' ? (
                <>
                  <LoaderCircle className="mc-spin" size={16} />
                  生成中…
                </>
              ) : (
                <>
                  <Play size={15} />
                  生成测试
                </>
              )}
            </button>
          </div>
          <div className="mc-result-head">
            <strong>模型回复</strong>
            {response && (
              <button type="button" onClick={copy}>
                <Copy size={14} />
                {copied || '复制'}
              </button>
            )}
          </div>
          <div className="mc-result" role="status" aria-busy={busy === 'testing'}>
            {testError ? (
              <div className="mc-error">
                <CircleAlert size={16} />
                {testError}
              </div>
            ) : response ? (
              <div className="mc-text">{response.text}</div>
            ) : (
              <div className="mc-empty">
                {busy === 'testing' ? (
                  <>
                    <LoaderCircle className="mc-spin" size={23} />
                    正在等待模型响应…
                  </>
                ) : (
                  <>
                    <MessageSquareText size={26} />
                    测试回复将在这里显示
                  </>
                )}
              </div>
            )}
          </div>
          {response && (
            <div className="mc-usage">
              <span>
                <Clock3 size={13} />
                {response.elapsed_ms.toLocaleString()} ms
              </span>
              {response.usage?.total_tokens != null && (
                <span>{response.usage.total_tokens.toLocaleString()} tokens</span>
              )}
              <span>{response.model}</span>
            </div>
          )}
        </section>
      </div>
    </div>
  )
}
