// These describe the database source only. A source may still have an older
// readable snapshot and desktop history can progress independently.
export const archiveNotices: Record<string, [string, string]> = {
  waiting_for_account: ['等待数据源', '微信历史库正在等待账号数据源。'],
  waiting_for_access: ['等待读取授权', '已发现本地消息库，需提供经授权的可读副本或已配置的数据源。'],
  ambiguous_account: ['账号待选择', '发现多个微信账号，请先指定本次同步的账号。'],
  snapshot_changed: ['等待稳定副本', '源库仍在写入，服务将稍后重试复制。'],
  missing_source: ['来源不可用', '未找到指定的历史来源，已保留之前可用的归档。'],
  identity_pending: ['群身份待核对', '部分群的历史库身份未通过核对或存在重名，已暂停合并对应群。'],
}
