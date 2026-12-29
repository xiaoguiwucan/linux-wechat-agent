import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  AlertCircle,
  ArrowLeft,
  ArrowUpRight,
  BadgeCheck,
  Check,
  ChevronRight,
  ContactRound,
  RefreshCw,
  Search,
  UsersRound,
  X,
} from 'lucide-react'
import { api, timeLabel } from './api'
import './Groups.css'

type Source = 'snapshot' | 'archive' | 'observed' | 'none'
type Group = {
  id: string
  name: string
  active: boolean
  configured: boolean
  archived: boolean
  ambiguous: boolean
  can_refresh: boolean
  mode: 'auto' | 'draft' | 'off'
  complete: boolean
  source: Source
  captured_at: string | null
  member_count: number | null
}
type Member = {
  name: string
  group_nickname: string
  nickname: string
  remark: string
  alias: string
  source: Exclude<Source, 'none'>
}
type Directory = { groups: Group[]; warnings: string[] }
type Profile = { group: Group; members: Member[]; warnings: string[] }
type Selection = { id: string; missing?: boolean }
const source = { snapshot: '微信群资料', archive: '本地归档', observed: '近期发言记录', none: '暂无名单' }
const mode = (g: Group) =>
  g.configured ? { auto: '自动回复', draft: '仅草稿', off: '接话已关' }[g.mode] : '未设接话'
const error = (e: unknown) => (e instanceof Error ? e.message : '读取失败，请重试')
const chatParam = () => new URLSearchParams(location.hash.split('?')[1]).get('chat') || ''
const key = (s: string) => s.trim().normalize('NFKC').toLocaleLowerCase()
const nameOf = (m: Member) => m.name || m.group_nickname || m.remark || m.nickname || m.alias || '未提供昵称'
function memberFields(m: Member) {
  const data: [string, string][] = [
    ['群昵称', m.group_nickname],
    ['备注', m.remark],
    ['昵称', m.nickname],
    ['微信号', m.alias],
  ]
  return data.filter(
    ([, value], i) => value && value !== nameOf(m) && data.findIndex(([, s]) => s === value) === i,
  )
}

function SearchBox({ name, value, set }: { name: string; value: string; set: (s: string) => void }) {
  return (
    <div className="gd-search">
      <Search size={16} aria-hidden />
      <input
        type="search"
        placeholder={name}
        aria-label={name}
        value={value}
        onChange={(e) => set(e.target.value)}
      />
      {value && (
        <button
          aria-label={'清空' + name}
          onClick={(e) => {
            e.currentTarget.parentElement?.querySelector('input')?.focus()
            set('')
          }}
        >
          <X size={15} />
        </button>
      )}
    </div>
  )
}

function Refresh({ reload, busy }: { reload: () => void; busy: boolean }) {
  return (
    <button
      type="button"
      className="gd-refresh"
      onClick={reload}
      aria-label="刷新目录"
      title="刷新目录"
      disabled={busy}
    >
      <RefreshCw size={16} className={busy ? 'spin' : ''} />
    </button>
  )
}

function Members({ profile }: { profile: Profile }) {
  const [query, setQuery] = useState('')
  const { group, members } = profile
  const needle = key(query)
  const matches = members.filter(
    (m) =>
      !needle ||
      [nameOf(m), m.group_nickname, m.nickname, m.remark, m.alias].some((s) => s && key(s).includes(needle)),
  )
  const observed = group.source === 'observed'
  const complete =
    !observed && group.complete && (group.member_count == null || group.member_count === members.length)
  const stamp =
    group.captured_at && Number.isFinite(Date.parse(group.captured_at)) ? timeLabel(group.captured_at) : null
  const tail = stamp ? ' · ' + stamp : ''
  return (
    <section className="gd-members" aria-labelledby="gd-members-heading">
      <div className="gd-members-head">
        <h3 id="gd-members-heading">
          {observed ? '近期发言人' : '群成员'}
          <small aria-live="polite">{needle ? '匹配 ' + matches.length : members.length}</small>
        </h3>
        {!!members.length && <SearchBox name="搜索成员或备注" value={query} set={setQuery} />}
      </div>
      {!!members.length && (
        <>
          <div className={'gd-source' + (complete ? '' : ' gd-partial')}>
            {complete ? <BadgeCheck size={15} /> : <AlertCircle size={15} />}
            <span>
              {source[group.source]}
              {tail} ·{' '}
              {observed ? '仅含发过消息的昵称，无法核对全员' : complete ? '名单已齐' : '仅有部分名单'}
            </span>
          </div>
          {matches.length ? (
            <ul
              className="gd-grid"
              key={needle}
              tabIndex={0}
              aria-label={observed ? '发言人列表' : '成员列表'}
            >
              {matches.map((m, i) => {
                const name = nameOf(m)
                const fields = memberFields(m)
                const details = fields.map(([label, value]) => label + ' ' + value).join(' · ')
                const color = Array.from(name).reduce((v, c) => v + (c.codePointAt(0) || 0), 0) % 5
                return (
                  <li key={i} title={name + (details ? ' · ' + details : '')}>
                    <span aria-hidden className={'gd-avatar gd-t' + color}>
                      {Array.from(name)[0]}
                    </span>
                    <div>
                      <b>{name}</b>
                      {details && <small>{details}</small>}
                      {m.source !== group.source && <small>{source[m.source]}</small>}
                    </div>
                  </li>
                )
              })}
            </ul>
          ) : (
            <div className="gd-empty" role="status">
              没有匹配的成员。<button onClick={() => setQuery('')}>清空搜索</button>
            </div>
          )}
        </>
      )}
      {!members.length && (
        <div className="gd-empty">
          <ContactRound size={30} aria-hidden />
          <b>尚未读取成员名单</b>
          {!group.ambiguous && (
            <span>
              {group.can_refresh
                ? '点击「同步本群成员」，从微信读取可见群成员。'
                : '在微信打开这个群，清空输入框并关闭弹窗后，刷新目录。'}
            </span>
          )}
        </div>
      )}
    </section>
  )
}

function GroupDetail({
  group,
  goBack,
  reload,
  busy,
  setBusy,
}: {
  group: Group
  goBack: () => void
  reload: () => void
  busy: boolean
  setBusy: (value: boolean) => void
}) {
  // Keep the last roster visible on errors, but never let a previous directory
  // result authorize an action after the user has refreshed the list.
  const [profile, setProfile] = useState<Profile & { entry: Group }>()
  const [problem, setProblem] = useState('')
  const [notice, setNotice] = useState('')
  const [retry, setRetry] = useState(0)
  const confirm = useRef<HTMLDialogElement>(null)
  const syncing = useRef(false)
  const verified = profile?.entry === group
  const g = verified ? profile.group : group
  const allowed = verified && g.active && !g.ambiguous && g.can_refresh
  const read = async () => {
    const result = await api<Profile>('/v1/groups?id=' + encodeURIComponent(group.id))
    if (result.group?.id !== group.id || result.group.name !== group.name || !Array.isArray(result.members))
      throw new Error('群资料已变化，请刷新目录。')
    return { ...result, entry: group }
  }
  useEffect(() => {
    let keep = true
    setProblem('')
    setNotice('')
    read()
      .then((data) => {
        if (keep) setProfile(data)
      })
      .catch((e) => {
        if (keep) setProblem(error(e))
      })
    return () => {
      keep = false
    }
  }, [group, retry])
  const sync = async () => {
    confirm.current?.close()
    if (syncing.current || !allowed || busy) return
    syncing.current = true
    setBusy(true)
    setProblem('')
    setNotice('')
    try {
      await api('/v1/refresh-members', { chat: g.name })
      const data = await read()
      setProfile(data)
      setNotice('已读取 ' + data.members.length + ' 条成员记录')
    } catch (e) {
      setProblem(error(e))
    } finally {
      syncing.current = false
      setBusy(false)
    }
  }
  return (
    <section className="gd-profile" aria-label="群资料" aria-busy={syncing.current}>
      <div className="gd-phone-bar">
        <button disabled={busy} onClick={goBack}>
          <ArrowLeft size={15} />
          切换群组
        </button>
        <Refresh busy={busy} reload={reload} />
      </div>
      <div className="gd-head">
        <div className="gd-title">
          <span className="gd-mark">
            <UsersRound aria-hidden size={23} />
          </span>
          <div>
            <h2 title={g.name}>{g.name}</h2>
            <p>
              {g.active && <span className="gd-current">微信当前群</span>}
              {g.member_count != null && <span>{g.member_count} 人</span>}
              {g.archived && <span>已归档</span>}
              <span>{mode(g)}</span>
            </p>
          </div>
        </div>
        <div className="gd-actions">
          {g.configured && !g.ambiguous && (
            <a className="btn" href={'#automation?chat=' + encodeURIComponent(g.name) + '&view=settings'}>
              接话设置
              <ArrowUpRight size={14} />
            </a>
          )}
          {allowed && (
            <button
              className="btn primary"
              disabled={busy || !profile}
              onClick={() => confirm.current?.showModal()}
            >
              <RefreshCw className={syncing.current ? 'spin' : ''} size={14} />
              {syncing.current ? '正在读取…' : '同步本群成员'}
            </button>
          )}
        </div>
      </div>
      {g.ambiguous && <p className="gd-warning">存在同名群，暂不能同步或定位接话规则。请在微信核对群名。</p>}
      {verified && !g.ambiguous && !allowed && !!profile?.members.length && (
        <p className="gd-hint">
          {g.active
            ? '请先结束搜索、处理草稿或弹窗，再刷新目录同步成员。'
            : '要同步成员，请先在微信打开这个群，再刷新目录。'}
        </p>
      )}
      {profile?.warnings?.length ? <p className="gd-warning">{profile.warnings.join(' ')}</p> : null}
      {problem && (
        <p className="gd-warning" role="alert">
          {problem}{' '}
          <button disabled={busy} onClick={() => setRetry(retry + 1)}>
            重读资料
          </button>
        </p>
      )}
      {notice && !problem && (
        <p className="gd-hint" role="status">
          <Check size={14} /> {notice}
        </p>
      )}
      {profile ? (
        <Members profile={profile} />
      ) : (
        !problem && (
          <div className="gd-empty" role="status">
            正在读取群资料…
          </div>
        )
      )}
      <dialog
        className="gd-dialog"
        ref={confirm}
        aria-labelledby="gd-dialog-title"
        aria-describedby="gd-dialog-info"
      >
        <h3 id="gd-dialog-title">同步「{g.name}」成员</h3>
        <p id="gd-dialog-info">
          将临时展开微信当前群的资料，读取可见成员后收起。期间请勿操作微信。不会切群或发送消息。
        </p>
        <div className="gd-actions">
          <button className="btn" onClick={() => confirm.current?.close()}>
            取消
          </button>
          <button className="btn primary" disabled={busy || !allowed} onClick={sync}>
            确认同步
          </button>
        </div>
      </dialog>
    </section>
  )
}

function select(groups: Group[], requested: string, previous?: string): Selection {
  if (requested) {
    const entries = groups.filter((g) => g.name === requested)
    if (entries.length === 1 && !entries[0].ambiguous) return { id: entries[0].id }
    return { id: '', missing: true }
  }
  const item = groups.find((g) => g.id === previous) || groups.find((g) => g.active) || groups[0]
  return { id: item?.id || '' }
}

export function Groups() {
  const [data, setData] = useState<Directory>()
  const [selected, setSelected] = useState<Selection>({ id: '' })
  const [showList, setShowList] = useState(false)
  const [refresh, setRefresh] = useState(0)
  const [query, setQuery] = useState('')
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState('')
  const [loading, setLoading] = useState(true)
  const outer = useRef<HTMLDivElement>(null)
  const goBack = () => {
    setShowList(true)
    window.requestAnimationFrame(() =>
      outer.current?.querySelector<HTMLInputElement>('.gd-index input')?.focus(),
    )
  }
  useLayoutEffect(() => {
    const box = outer.current
    if (!box) return
    const parent = box.closest('main')
    const size = () => {
      const top = box.getBoundingClientRect().top + window.scrollY
      const padding = parent ? parseFloat(getComputedStyle(parent).paddingBottom) : 20
      box.style.setProperty('--gd-room', Math.ceil(top + padding + 2) + 'px')
    }
    size()
    const observer = new ResizeObserver(size)
    if (parent) observer.observe(parent)
    window.addEventListener('resize', size)
    return () => {
      observer.disconnect()
      window.removeEventListener('resize', size)
    }
  }, [])
  useEffect(() => {
    let keep = true
    setLoading(true)
    setProblem('')
    api<Directory>('/v1/groups')
      .then((res) => {
        if (!keep) return
        if (!Array.isArray(res.groups)) throw new Error('目录不完整，请重试。')
        setData(res)
        setSelected((prev) => select(res.groups, prev.id ? '' : chatParam(), prev.id))
      })
      .catch((e) => {
        if (keep) setProblem(error(e))
      })
      .finally(() => {
        if (keep) setLoading(false)
      })
    return () => {
      keep = false
    }
  }, [refresh])
  useEffect(() => {
    const navigate = () => {
      if (!data || !chatParam() || busy) return
      setQuery('')
      setSelected(select(data.groups, chatParam()))
      setShowList(false)
    }
    window.addEventListener('hashchange', navigate)
    return () => window.removeEventListener('hashchange', navigate)
  }, [data, busy])
  const groups = data?.groups || []
  const needle = key(query)
  const filtered = groups.filter((g) => key(g.name).includes(needle))
  const current = groups.find((g) => g.id === selected.id)
  const reload = () => setRefresh((prev) => prev + 1)
  const blocked = busy || loading
  const open = (g: Group) => {
    setSelected({ id: g.id })
    setShowList(false)
    if (window.matchMedia('(max-width: 760px)').matches)
      window.requestAnimationFrame(() =>
        outer.current?.querySelector<HTMLButtonElement>('.gd-phone-bar button')?.focus(),
      )
  }
  return (
    <div ref={outer} className={'wd-groups panel' + (showList || !current ? ' gd-show-index' : '')}>
      <section className="gd-index" aria-label="群组目录">
        <div className="gd-index-title">
          <h2>
            群组目录 <small>{groups.length}</small>
          </h2>
          <Refresh busy={blocked} reload={reload} />
        </div>
        <SearchBox name="搜索群名" value={query} set={setQuery} />
        {problem && (
          <p className="gd-warning" role="alert">
            {problem}{' '}
            <button disabled={blocked} onClick={reload}>
              重试
            </button>
          </p>
        )}
        {selected.missing && <p className="gd-warning">无法唯一定位该群，请从列表选择。</p>}
        {data?.warnings?.length ? <p className="gd-warning">{data.warnings.join(' ')}</p> : null}
        <div className="gd-list" aria-busy={loading}>
          {filtered.map((g) => (
            <button key={g.id} disabled={blocked} onClick={() => open(g)} aria-pressed={g.id === selected.id}>
              <span className="gd-mark">
                <UsersRound size={17} />
              </span>
              <span>
                <strong title={g.name}>{g.name}</strong>
                <small>
                  {g.active && <span className="gd-current">微信当前群</span>}
                  {g.ambiguous ? '有同名群' : mode(g)}
                  {g.member_count != null && ' · ' + g.member_count + ' 人'}
                </small>
              </span>
              <ChevronRight size={14} />
            </button>
          ))}
          {!filtered.length && !problem && (
            <div className="gd-empty" role="status">
              {loading ? '正在读取目录…' : needle ? '没有匹配的群组' : '暂无已知群组'}
              {needle ? (
                <button onClick={() => setQuery('')}>清空搜索</button>
              ) : (
                !loading && <span>在微信打开一个群，再刷新目录。</span>
              )}
            </div>
          )}
        </div>
        <p className="gd-index-foot">显示当前群、已设规则和已归档的群。查看资料不会切换微信。</p>
      </section>
      {current ? (
        <GroupDetail
          key={JSON.stringify([current.id, current.name])}
          group={current}
          goBack={goBack}
          reload={reload}
          busy={blocked}
          setBusy={setBusy}
        />
      ) : (
        <div className="gd-empty gd-placeholder">
          <UsersRound size={32} />
          {loading ? '正在读取…' : '选择群组，查看成员与接话状态'}
        </div>
      )}
    </div>
  )
}
