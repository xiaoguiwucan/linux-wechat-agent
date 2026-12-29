import { useEffect, useState } from 'react'
import { pageData } from './api'

type Group = {
  username: string
  display_name?: string
  is_group?: number | boolean
  source?: string
  source_note?: string
  archived_only?: boolean
}

// Only explicit selections carry over between the three memory pages. Recheck
// the identifier against the directory on each mount, never match by name.
let chosen = ''
export function useMemoryGroups(allowAll: boolean) {
  const [groups, setGroups] = useState<Group[]>([])
  const [chat, setChat] = useState('')
  const [pending, setPending] = useState(true)
  const [error, setError] = useState('')
  const [revision, reload] = useState(0)
  function refresh() {
    setError('')
    setPending(true)
    reload((value) => value + 1)
  }

  useEffect(() => {
    let active = true
    setPending(true)
    setError('')
    pageData<{ chats?: Group[] }>('/api/chats', revision > 0)
      .then((data) => {
        if (!active) return
        if (!Array.isArray(data.chats)) throw new Error('群组目录格式有误')
        const rows = data.chats.filter(
          (row) =>
            typeof row?.username === 'string' &&
            row.username.trim() &&
            (row.is_group === true ||
              row.is_group === 1 ||
              (row.is_group == null && row.username.endsWith('@chatroom'))),
        )
        setGroups(rows)
        setChat((current) => {
          const requested = current || chosen
          if (requested) return rows.some((row) => row.username === requested) ? requested : ''
          return allowAll ? '' : rows[0]?.username || ''
        })
      })
      .catch((e) => {
        if (active) setError(e instanceof Error ? e.message : '群组目录暂不可用')
      })
      .finally(() => {
        if (active) setPending(false)
      })
    return () => {
      active = false
    }
  }, [revision, allowAll])

  function select(id: string) {
    if (id ? !groups.some((row) => row.username === id) : !allowAll) return
    chosen = id
    setChat(id)
  }
  return {
    chat,
    groups,
    select,
    pending,
    error,
    refresh,
  }
}
