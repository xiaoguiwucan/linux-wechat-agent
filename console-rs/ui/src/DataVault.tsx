import { useCallback, useEffect, useMemo, useRef, useState, type ChangeEvent, type ReactNode } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  Copy,
  Database,
  Download,
  FileJson,
  HardDrive,
  Image as ImageIcon,
  ImageOff,
  Layers,
  Loader2,
  MessagesSquare,
  RefreshCw,
  RotateCcw,
  Search,
  Sparkles,
  Upload,
  X,
  Zap,
} from 'lucide-react';
import { api, pageData, type Notify } from './api';
import { useMemoryGroups } from './useMemoryGroups';
import './DataVault.css';

type Page = 'database' | 'photos';
type PhotoStatus = 'all' | 'success' | 'failed' | 'pending';
type ItemStatus = Exclude<PhotoStatus, 'all'>;

interface DbInfo {
  exists?: boolean;
  type?: string;
  path?: string;
  size?: string;
  bytes?: number;
  scoped_estimated_size?: string;
  scoped_estimated_bytes?: number;
}

interface DbModule {
  key: string;
  label?: string;
  table?: string;
  database?: string;
  scoped_rows?: number;
  total_rows?: number;
  estimated_bytes?: number;
}

interface DbOverview {
  chat_username?: string;
  chat_display_name?: string;
  total_size?: string;
  total_bytes?: number;
  databases?: DbInfo[];
  modules?: DbModule[];
  export_modules?: { key: string; label?: string }[];
}

interface ExportResult {
  json?: unknown;
  backup?: unknown;
  manifest?: { chat_display_name?: string };
  size?: string;
  bytes?: number;
}

interface ImportResult {
  message?: string;
  imported?: Record<string, number | string>;
}

interface Photo {
  last_run?: { error?: string };
  message_uid: string;
  chat_username?: string;
  analysis_status?: string;
  thumb_url?: string;
  media_url?: string;
  sender_name?: string;
  create_time?: number | string;
  media_type?: string;
  type_label?: string;
  summary?: string;
  media_error?: string;
  tags?: string[];
  text?: string;
  details?: Record<string, unknown>;
}

type PhotoStats = Record<string, number | undefined>;

interface AutoState {
  policy_controlled?: boolean;
  capture?: boolean;
  running?: boolean;
  enabled?: boolean;
  last_processed?: number;
  last_success?: number;
  last_failed?: number;
  last_skip_reason?: string;
  last_error?: string;
}

interface PhotosPayload {
  engine?: string;
  chat_username?: string;
  items?: Photo[];
  stats?: PhotoStats;
  auto?: AutoState;
  chat_display_name?: string;
}

interface RetryBody {
  chat: string;
  limit: number;
  message_uids?: string[];
  failed_only?: boolean;
  pending_only?: boolean;
}

interface RetryResult {
  results?: {error?: string}[];
  processed?: number;
  success?: number;
  failed?: number;
}

interface AutoSettings {
  enabled?: boolean;
  auto_enabled?: boolean;
  auto_analyze_chats?: string[];
  auto_analyze_image_messages?: boolean;
}

interface AutoRunResult {
  skipped?: boolean;
  reason?: string;
  last_processed?: number;
  last_success?: number;
  last_failed?: number;
}

type Output = { text: string; name: string } | null;

const STATUS_FILTERS: { key: PhotoStatus; label: string }[] = [
  { key: 'all', label: '全部' },
  { key: 'success', label: '已解析' },
  { key: 'failed', label: '失败' },
  { key: 'pending', label: '待解析' },
];

const STATUS_TEXT: Record<ItemStatus, string> = { success: '已解析', failed: '解析失败', pending: '待解析' };
const PREVIEW_LIMIT = 20000;
const IMPORT_LIMIT = 12_000_000;
const PAGE_SIZE = 120;

function mediaUrl(raw?: string): string {
  if (typeof raw !== 'string' || !raw.startsWith('/media/')) return '';
  try {
    const decoded = decodeURIComponent(raw);
    if (
      /[\\?#\u0000-\u001f]/.test(decoded) ||
      decoded.split('/').some((part) => part === '..' || part === '.')
    )
      return '';
    const url = new URL(raw, location.origin);
    return url.origin === location.origin && url.pathname.startsWith('/media/') ? url.pathname : '';
  } catch {
    return '';
  }
}

function photoText(value: unknown): string {
  if (typeof value === 'string') return value;
  if (value && typeof value === 'object' && 'preview' in value && typeof value.preview === 'string') {
    return value.preview + '…';
  }
  return '';
}

function normalizePhoto(p: Photo): Photo {
  return {
    ...p,
    thumb_url: mediaUrl(p.thumb_url),
    media_url: mediaUrl(p.media_url),
    tags: Array.isArray(p.tags) ? p.tags.filter((t) => typeof t === 'string') : [],
    summary: photoText(p.summary),
    media_error: photoText(p.media_error),
    text: photoText(p.text),
    sender_name: photoText(p.sender_name),
  };
}

function PreviewImage({ src, alt }: { src?: string; alt: string }) {
  const [failed, setFailed] = useState('');
  if (!src || failed === src)
    return (
      <span className="dv-noimg">
        <ImageOff size={18} />
        无预览
      </span>
    );
  return <img src={src} loading="lazy" alt={alt} onError={() => setFailed(src)} />;
}

function formatSize(bytes?: number): string {
  const n = Number(bytes || 0);
  if (!Number.isFinite(n) || n <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${i === 0 || v >= 100 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}

function fmtNumber(v?: number | string): string {
  const n = Number(v || 0);
  return Number.isFinite(n) ? n.toLocaleString('zh-CN') : '0';
}

function fmtTime(v?: number | string): string {
  if (!v) return '--';
  const n = typeof v === 'number' ? v : Number(v);
  const d = Number.isFinite(n) ? new Date(n < 1e12 ? n * 1000 : n) : new Date(String(v));
  if (Number.isNaN(d.getTime())) return String(v);
  return d.toLocaleString('zh-CN', { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' });
}

function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function safeFileName(s: string): string {
  return s.replace(/[\\/:*?"<>|\s]+/g, '_') || 'chat';
}

function downloadJson(name: string, text: string): void {
  const blob = new Blob([text], { type: 'application/json;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1500);
}

function statusOf(p: Photo): ItemStatus {
  if (p.analysis_status === 'success') return 'success';
  if (p.analysis_status === 'failed') return 'failed';
  return 'pending';
}

function verifyBackup(text: string, chat: string, photosOnly: boolean): void {
  let backup;
  try {
    backup = JSON.parse(text);
  } catch {
    throw new Error('备份内容不是有效的 JSON');
  }
  if (!chat || backup?.manifest?.chat_username !== chat) throw new Error('备份缺少群标识或与当前群不匹配');
  const data = backup.data;
  if (!data || typeof data !== 'object' || Array.isArray(data) || !Object.keys(data).length)
    throw new Error('备份未包含可恢复的数据表');
  if (photosOnly && !Array.isArray(data.message_media) && !Array.isArray(data.image_understanding_cache))
    throw new Error('备份中没有照片记录或解析结果');
  for (const [table, rows] of Object.entries(data)) {
    if (
      !Array.isArray(rows) ||
      (typeof backup.manifest.tables?.[table] === 'number' && rows.length !== backup.manifest.tables[table])
    )
      throw new Error('备份数据表与清单不符，请重新导出');
  }
}

function exportText(r: ExportResult, chat: string, photosOnly: boolean): string {
  // Use the original JSON string to preserve 64-bit message IDs. Legacy
  // responses may replace long strings with a preview object.
  if (typeof r.json !== 'string' || !r.json.trim())
    throw new Error('服务未返回完整的备份文件，请核对后端版本');
  verifyBackup(r.json, chat, photosOnly);
  return r.json;
}

function importSummary(r: ImportResult): string {
  const parts = Object.entries(r.imported || {})
    .map(([k, v]) => `${k}:${v}`)
    .join(' ');
  return `${r.message || '导入完成'}${parts ? ` · ${parts}` : ''}`;
}

function StatusIcon({ status, size = 13 }: { status: ItemStatus; size?: number }) {
  if (status === 'success') return <CheckCircle2 size={size} />;
  if (status === 'failed') return <AlertTriangle size={size} />;
  return <Clock size={size} />;
}

function Empty({ icon, text }: { icon: ReactNode; text: string }) {
  return (
    <div className="dv-empty">
      {icon}
      <span>{text}</span>
    </div>
  );
}

function OutputBox({ output, onCopy }: { output: Output; onCopy: (text: string) => void }) {
  if (!output) return null;
  const truncated = output.text.length > PREVIEW_LIMIT;
  const preview = truncated
    ? `${output.text.slice(0, PREVIEW_LIMIT)}\n…（预览已截断，复制 / 下载为完整内容）`
    : output.text;
  return (
    <div className="dv-output">
      <div className="dv-output-bar">
        <span title={output.name}>
          <FileJson size={13} />
          {output.name}
        </span>
        <div>
          <button type="button" className="btn ghost" onClick={() => onCopy(output.text)}>
            <Copy size={13} />
            复制
          </button>
          <button type="button" className="btn ghost" onClick={() => downloadJson(output.name, output.text)}>
            <Download size={13} />
            下载
          </button>
        </div>
      </div>
      <textarea readOnly value={preview} rows={6} spellCheck={false} aria-label="导出结果预览" />
    </div>
  );
}

interface ImportBoxProps {
  label: string;
  value: string;
  state: string;
  disabled: boolean;
  running: boolean;
  onChange: (v: string) => void;
  onFile: (e: ChangeEvent<HTMLInputElement>) => void;
  onImport: () => void;
}

function ImportBox({ label, value, state, disabled, running, onChange, onFile, onImport }: ImportBoxProps) {
  return (
    <>
      <p className="dv-note">
        <AlertTriangle size={14} />
        <span>导入会写入当前群的{label}，可能覆盖已有记录且无法自动撤销，执行前会再次确认。</span>
      </p>
      <textarea
        value={value}
        disabled={disabled}
        onChange={(e: ChangeEvent<HTMLTextAreaElement>) => onChange(e.target.value)}
        placeholder="粘贴备份 JSON，或点击「选择文件」载入…"
        rows={5}
        spellCheck={false}
        aria-label={`${label}备份 JSON`}
      />
      <div className="dv-actions">
        <span className="btn dv-file">
          <Upload size={14} />
          选择文件
          <input
            type="file"
            disabled={disabled}
            accept=".json,application/json"
            onChange={onFile}
            aria-label="选择备份文件"
          />
        </span>
        {value && (
          <button type="button" disabled={disabled} className="btn ghost" onClick={() => onChange('')}>
            <X size={14} />
            清空
          </button>
        )}
        <button type="button" className="btn danger" disabled={disabled || !value.trim()} onClick={onImport}>
          {running ? <Loader2 size={14} className="dv-spin" /> : <Upload size={14} />}
          {running ? '导入中…' : '确认导入'}
        </button>
      </div>
      {state && <p className="dv-state">{state}</p>}
    </>
  );
}

export function DataVault({ notify, page }: { notify: Notify; page: Page }) {
  const directory = useMemoryGroups(false);
  const { chat, groups: chats, pending: chatsLoading } = directory;
  const [loadError, setLoadError] = useState('');
  const [busy, setBusy] = useState<string | null>(null);

  const [overview, setOverview] = useState<DbOverview | null>(null);
  const [dbLoading, setDbLoading] = useState<boolean>(false);
  const [selectedModules, setSelectedModules] = useState<Set<string>>(() => new Set());
  const [dbOutput, setDbOutput] = useState<Output>(null);
  const [dbImport, setDbImport] = useState<string>('');
  const [dbState, setDbState] = useState<string>('');

  const [photos, setPhotos] = useState<PhotosPayload | null>(null);
  const [photoLoading, setPhotoLoading] = useState<boolean>(false);
  const [photoStatus, setPhotoStatus] = useState<PhotoStatus>('all');
  const [offset, setOffset] = useState(0);
  const [query, setQuery] = useState<string>('');
  const [selectedUid, setSelectedUid] = useState<string>('');
  const [retryLimit, setRetryLimit] = useState<number>(20);
  const [autoSettings, setAutoSettings] = useState<AutoSettings | null>(null);
  const [photoAction, setPhotoAction] = useState<string>('');
  const [photoOutput, setPhotoOutput] = useState<Output>(null);
  const [photoImport, setPhotoImport] = useState<string>('');
  const [photoState, setPhotoState] = useState<string>('');

  const dbSeq = useRef<number>(0);
  const photoSeq = useRef<number>(0);
  const detailRef = useRef<HTMLElement | null>(null);
  const uploadInput = useRef<HTMLInputElement | null>(null);

  const loadDatabase = useCallback(async (target: string): Promise<void> => {
    if (!target) {
      ++dbSeq.current;
      setDbLoading(false);
      setOverview(null);
      return;
    }
    const id = ++dbSeq.current;
    setLoadError('');
    setDbLoading(true);
    try {
      const data = await api<DbOverview>(`/api/memory/databases?chat=${encodeURIComponent(target)}`);
      if (id !== dbSeq.current) return;
      if (data.chat_username !== target || !Array.isArray(data.modules) || !Array.isArray(data.databases))
        throw new Error('数据库概览缺少目标群数据');
      setOverview(data);
      setSelectedModules(
        new Set((data.modules || []).filter((m) => Number(m.scoped_rows || 0) > 0).map((m) => m.key)),
      );
    } catch (e: unknown) {
      if (id === dbSeq.current) {
        setOverview(null);
        setSelectedModules(new Set());
        setLoadError(`数据库暂时不可用。 ${errMsg(e)}`);
      }
    } finally {
      if (id === dbSeq.current) setDbLoading(false);
    }
  }, []);

  const loadPhotos = useCallback(
    async (target: string, status: PhotoStatus, start: number): Promise<void> => {
      if (!target) {
        ++photoSeq.current;
        setPhotoLoading(false);
        setAutoSettings(null);
        setPhotos(null);
        return;
      }
      const id = ++photoSeq.current;
      setLoadError('');
      setPhotoLoading(true);
      try {
        const params = new URLSearchParams({
          chat: target,
          status,
          limit: String(PAGE_SIZE),
          offset: String(start),
        });
        // The image list does not depend on the optional automation settings.
        void pageData<{ config?: { skills?: { image_understanding?: AutoSettings } } }>('/api/status-lite')
          .then((r) => r.config?.skills?.image_understanding ?? null)
          .catch(() => null)
          .then((settings) => {
            if (id === photoSeq.current) setAutoSettings(settings);
          });
        const data = await api<PhotosPayload>(`/api/photos?${params.toString()}`);
        if (id !== photoSeq.current) return;
        if (data.chat_username !== target || !Array.isArray(data.items))
          throw new Error('照片列表缺少目标群数据');
        const items = data.items
          .filter(
            (p) =>
              typeof p?.message_uid === 'string' &&
              !!p.message_uid.trim() &&
              (!p.chat_username || p.chat_username === target),
          )
          .map(normalizePhoto);
        setPhotos({ ...data, items });
        setSelectedUid((prev) =>
          items.some((p) => p.message_uid === prev) ? prev : items[0]?.message_uid || '',
        );
      } catch (e: unknown) {
        if (id === photoSeq.current) {
          setPhotos(null);
          setAutoSettings(null);
          setLoadError(`照片库暂时不可用。 ${errMsg(e)}`);
        }
      } finally {
        if (id === photoSeq.current) setPhotoLoading(false);
      }
    },
    [],
  );

  useEffect(() => {
    if (page === 'database') void loadDatabase(chat);
  }, [page, chat, loadDatabase]);

  useEffect(() => {
    if (page === 'photos') void loadPhotos(chat, photoStatus, offset);
  }, [page, chat, photoStatus, offset, loadPhotos]);

  const chatName =
    chats.find(c=>c.username===chat)?.display_name ||
    photos?.chat_display_name ||
    overview?.chat_display_name ||
    chat ||
    '--';

  const run = async (key: string, fn: () => Promise<void>): Promise<void> => {
    if (busy) return;
    setBusy(key);
    try {
      await fn();
    } catch (e: unknown) {
      notify(errMsg(e), true);
    } finally {
      setBusy(null);
    }
  };

  const onChatChange = (e: ChangeEvent<HTMLSelectElement>): void => {
    dbSeq.current++;
    photoSeq.current++;
    directory.select(e.target.value);
    setOffset(0);
    setQuery('');
    setLoadError('');
    setAutoSettings(null);
    setDbImport('');
    setPhotoImport('');
    setSelectedModules(new Set());
    setOverview(null);
    setPhotos(null);
    setSelectedUid('');
    setDbOutput(null);
    setDbState('');
    setPhotoOutput(null);
    setPhotoState('');
    setPhotoAction('');
  };

  const refresh = (): void => {
    directory.refresh();
    if (!chat) return;
    if (page === 'database') void loadDatabase(chat);
    else void loadPhotos(chat, photoStatus, offset);
  };

  const copyText = async (text: string): Promise<void> => {
    try {
      await navigator.clipboard.writeText(text);
      notify('已复制到剪贴板');
    } catch {
      notify('复制失败，请手动选择文本', true);
    }
  };

  const readFile = async (e: ChangeEvent<HTMLInputElement>, set: (v: string) => void): Promise<void> => {
    const input = e.currentTarget;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    if (file.size > IMPORT_LIMIT) return notify('文件超过 12 MB，请按模块拆分备份', true);
    const seq = page === 'database' ? dbSeq : photoSeq;
    const current = seq.current;
    try {
      const content = await file.text();
      if (seq.current !== current) return;
      set(content);
      notify(`已载入 ${file.name}（${formatSize(file.size)}）`);
    } catch (err: unknown) {
      notify(`读取文件失败：${errMsg(err)}`, true);
    }
  };

  /* ---------- 数据库 ---------- */

  const modules = useMemo<DbModule[]>(() => overview?.modules ?? [], [overview]);
  const databases = useMemo<DbInfo[]>(() => overview?.databases ?? [], [overview]);

  const moduleGroups = useMemo(() => {
    const groups: { key: string; label: string; items: DbModule[] }[] = [];
    for (const m of modules) {
      const key = m.database === 'memory' ? 'memory' : 'ai';
      let g = groups.find((x) => x.key === key);
      if (!g) {
        g = { key, label: key === 'memory' ? (chat.startsWith('ws_')?'工作台消息库':'原始微信记忆库') : 'AI 派生记忆库', items: [] };
        groups.push(g);
      }
      g.items.push(m);
    }
    return groups;
  }, [modules,chat]);

  const totalScoped = useMemo(() => modules.reduce((s, m) => s + Number(m.scoped_rows || 0), 0), [modules]);
  const selectedStats = useMemo(() => {
    let rows = 0;
    let bytes = 0;
    let count = 0;
    for (const m of modules) {
      if (!selectedModules.has(m.key)) continue;
      count += 1;
      rows += Number(m.scoped_rows || 0);
      bytes += Number(m.estimated_bytes || 0);
    }
    return { rows, bytes, count };
  }, [modules, selectedModules]);

  const toggleModule =
    (key: string) =>
    (e: ChangeEvent<HTMLInputElement>): void => {
      const checked = e.target.checked;
      setSelectedModules((prev) => {
        const next = new Set(prev);
        if (checked) next.add(key);
        else next.delete(key);
        return next;
      });
    };

  const toggleGroup = (items: DbModule[]): void => {
    const allOn = items.every((m) => selectedModules.has(m.key));
    setSelectedModules((prev) => {
      const next = new Set(prev);
      for (const m of items) {
        if (allOn) next.delete(m.key);
        else next.add(m.key);
      }
      return next;
    });
  };

  const exportDatabase = (all: boolean): Promise<void> =>
    run(all ? 'db-export-full' : 'db-export-sel', async () => {
      if (!chat) throw new Error('请先选择群组');
      const source = overview?.export_modules?.length ? overview.export_modules : modules;
      const items = all
        ? source.map((m) => m.key)
        : modules.filter((m) => selectedModules.has(m.key)).map((m) => m.key);
      if (!items.length) throw new Error('至少选择一个导出模块');
      setDbState('导出中…');
      try {
        const r = await api<ExportResult>('/api/memory/export', {
          chat,
          scope: all ? 'full' : 'selected',
          items,
        });
        const text = exportText(r, chat, false);
        const name = `wechat-agent-${safeFileName(r.manifest?.chat_display_name || chatName)}-${Date.now()}.json`;
        setDbOutput({ text, name });
        downloadJson(name, text);
        const msg = `导出完成：${r.size || formatSize(r.bytes ?? new Blob([text]).size)}`;
        setDbState(msg);
        notify(msg);
      } catch (e: unknown) {
        setDbState(`导出失败：${errMsg(e)}`);
        throw e;
      }
    });

  const importBackup = (photoOnly: boolean): Promise<void> =>
    run(photoOnly ? 'photo-import' : 'db-import', async () => {
      if (!chat) throw new Error('请先选择群组');
      const text = (photoOnly ? photoImport : dbImport).trim();
      if (!text) throw new Error('请粘贴或选择备份 JSON');
      const body = { chat, backup_json: text, confirm_action: true };
      if (new Blob([JSON.stringify(body)]).size > IMPORT_LIMIT)
        throw new Error('导入请求超过 12 MB，请按模块拆分备份');
      verifyBackup(text, chat, photoOnly);
      const label = photoOnly ? '照片记忆' : '记忆数据库';
      const ok = window.confirm(
        `确认将${label}备份导入到「${chatName}」？\n群标识 ${chat}\n\n导入会写入当前群数据，可能覆盖已有记录，且无法自动撤销。`,
      );
      if (!ok) return;
      const setState = photoOnly ? setPhotoState : setDbState;
      setState('导入中…');
      try {
        const r = await api<ImportResult>(photoOnly ? '/api/photos/import' : '/api/memory/import', body);
        setState(importSummary(r));
        notify(r.message || `${label}导入完成`);
      } catch (e: unknown) {
        setState(`导入失败：${errMsg(e)}`);
        throw e;
      }
      if (page === 'database') await loadDatabase(chat);
      else await loadPhotos(chat, photoStatus, offset);
    });

  /* ---------- 照片 ---------- */

  const photoItems = useMemo<Photo[]>(() => photos?.items ?? [], [photos]);
  const stats: PhotoStats = photos?.stats ?? {};

  const countOf = (k: PhotoStatus): number => {
    if (k === 'all') {
      const total = stats.total;
      return Number(
        total ?? Number(stats.success || 0) + Number(stats.failed || 0) + Number(stats.pending || 0),
      );
    }
    return Number(stats[k] || 0);
  };

  const visiblePhotos = useMemo<Photo[]>(() => {
    const q = query.trim().toLowerCase();
    if (!q) return photoItems;
    return photoItems.filter((p) =>
      [p.sender_name, p.summary, p.text, p.media_error, p.message_uid, ...(p.tags || [])].some((s) =>
        (s || '').toLowerCase().includes(q),
      ),
    );
  }, [photoItems, query]);

  const selectedPhoto = useMemo<Photo | null>(
    () => visiblePhotos.find((p) => p.message_uid === selectedUid) ?? visiblePhotos[0] ?? null,
    [visiblePhotos, selectedUid],
  );

  const autoEnabled: boolean | null = useMemo(() => {
    if (!chat) return null;
    if (photos?.auto?.policy_controlled) return photos.auto.enabled === true;
    if (autoSettings) {
      const list = Array.isArray(autoSettings.auto_analyze_chats) ? autoSettings.auto_analyze_chats : [];
      return Boolean(autoSettings.auto_analyze_image_messages && list.includes(chat));
    }
    return null;
  }, [chat, autoSettings, photos?.auto]);

  const autoText = useMemo<string>(() => {
    const a: AutoState = photos?.auto ?? {};
    const bits: string[] = [];
    if (autoEnabled && (autoSettings?.enabled === false || autoSettings?.auto_enabled === false))
      bits.push('本群已选择，请在技能管理启用图片理解和自动处理');
    else if (autoEnabled) bits.push('本群已开启自动解析');
    else if (autoEnabled === null) bits.push('自动入库状态未同步');
    else bits.push('自动解析未开启');
    if (a.running) bits.push('全局任务运行中');
    if (a.last_processed && autoEnabled) {
      bits.push(
        `上轮所有群共 ${fmtNumber(a.last_processed)} 张，成功 ${fmtNumber(a.last_success)}，失败 ${fmtNumber(a.last_failed)}`,
      );
    }
    if (a.last_skip_reason && autoEnabled) bits.push(`状态 ${a.last_skip_reason}`);
    if (a.last_error) bits.push(`任务错误 ${photoText(a.last_error)}`);
    return bits.join(' · ');
  }, [photos, autoEnabled, autoSettings]);

  const uploadOriginal = (file:File) => run('upload',async () => {
    if (!chat || !photos || photos.chat_username!==chat) throw new Error('请先核对所属群');
    if (!file.size || file.size>8_000_000) throw new Error('请选择 8 MB 以内的原图');
    if((autoEnabled||photos.auto?.enabled) && photos.engine!=='ocr' && !window.confirm('本群开启了自动解析，原图将交给已配置的视觉模型。确认上传到「'+chatName+'」？'))return;
    const seq=photoSeq.current;
    const base64=await new Promise<string>((resolve,reject)=>{
      const reader=new FileReader();
      reader.onload=()=>resolve(String(reader.result).split(',')[1] || '');
      reader.onerror=()=>reject(new Error('无法读取图片'));
      reader.readAsDataURL(file);
    });
    if(seq!==photoSeq.current) return;
    const result=await api<{message_uid:string;chat_username:string;duplicate:boolean}>('/api/photos/upload',{chat,base64});
    if (seq!==photoSeq.current) return;
    if (!result.message_uid || result.chat_username!==chat) throw new Error('无法核对照片归属，请刷新查看');
    setPhotoStatus('all');setOffset(0);setQuery('');setSelectedUid(result.message_uid);
    if (offset===0 && photoStatus==='all') await loadPhotos(chat,'all',0);
    notify(result.duplicate?'该照片已存在，无需重复导入':'已保存到「'+chatName+'」，未向微信发送');
  });

  const selectPhoto = (uid: string): void => {
    setSelectedUid(uid);
    if (window.matchMedia('(max-width: 959px)').matches) {
      window.requestAnimationFrame(() =>
        detailRef.current?.scrollIntoView({ behavior: 'smooth', block: 'start' }),
      );
    }
  };

  const retry = (opts: { uid?: string; failedOnly?: boolean; pendingOnly?: boolean }): Promise<void> => {
    const key = opts.uid ? 'retry-one' : opts.failedOnly ? 'retry-failed' : 'retry-pending';
    return run(key, async () => {
      if (!chat) throw new Error('请先选择群组');
      if (opts.uid && !photoItems.some((p) => p.message_uid === opts.uid))
        throw new Error('请重新选择当前群的照片');
      if (opts.uid) {
        if (!window.confirm(`确认将「${chatName}」的这张图片交给图片理解模型重新解析？可能产生调用费用。`))
          return;
      } else {
        const kind = opts.failedOnly ? '解析失败' : '待解析';
        const ok = window.confirm(
          `将在「${chatName}」选取最多 ${retryLimit} 张${kind}的图片，交给图片理解模型。当前页的搜索条件不适用于批量解析，可能产生调用费用。\n\n确认继续？`,
        );
        if (!ok) return;
      }
      const body: RetryBody = { chat, limit: opts.uid ? 1 : retryLimit };
      if (opts.uid) body.message_uids = [opts.uid];
      if (opts.failedOnly) body.failed_only = true;
      if (opts.pendingOnly) body.pending_only = true;
      setPhotoAction('正在解析图片…');
      try {
        const r = await api<RetryResult>('/api/photos/retry', body);
        const reason=r.results?.find(item=>item.error)?.error;
        const msg = `完成 ${fmtNumber(r.processed)} 张 · 成功 ${fmtNumber(r.success)} · 失败 ${fmtNumber(r.failed)}`+(reason?' · '+reason:'');
        setPhotoAction(msg);
        notify(msg, Number(r.failed || 0) > 0 && Number(r.success || 0) === 0);
      } catch (e: unknown) {
        setPhotoAction(`解析失败：${errMsg(e)}`);
        throw e;
      }
      await loadPhotos(chat, photoStatus, offset);
    });
  };

  const toggleAuto = (enabled: boolean): Promise<void> =>
    run('auto', async () => {
      if (!chat) throw new Error('请先选择群组');
      if (enabled) {
        const ok = window.confirm(
          `开启「${chatName}」图片自动入库后，后台会定期把待处理图片交给图片理解模型，可能产生调用费用。\n\n确认开启？`,
        );
        if (!ok) return;
      }
      setPhotoAction(enabled ? '正在开启当前群自动入库…' : '正在关闭当前群自动入库…');
      try {
        const r = await api<{ settings?: AutoSettings }>('/api/photos/auto-config', { chat, enabled });
        setAutoSettings(r.settings ?? null);
        setPhotoAction('');
        notify(enabled ? '已开启当前群自动入库' : '已关闭当前群自动入库');
      } catch (e: unknown) {
        setPhotoAction(`操作失败：${errMsg(e)}`);
        throw e;
      }
      await loadPhotos(chat, photoStatus, offset);
    });

  // A manual run is scoped to the currently selected group.
  const runAuto = () =>
    run('auto-run', async () => {
      if (
        !window.confirm(
          '现在检查「'+chatName+'」的待处理原图。使用视觉模型时可能产生费用，确认执行？',
        )
      )
        return;
      const r = await api<AutoRunResult>('/api/photos/auto-run', {chat});
      setPhotoAction(
        r.skipped
          ? '本轮跳过，暂无任务或技能未开启'
          : `本轮共处理 ${fmtNumber(r.last_processed)} 张，成功 ${fmtNumber(r.last_success)}，失败 ${fmtNumber(r.last_failed)}`,
      );
      await loadPhotos(chat, photoStatus, offset);
    });

  const exportPhotos = (): Promise<void> =>
    run('photo-export', async () => {
      if (!chat) throw new Error('请先选择群组');
      setPhotoState('导出中…');
      try {
        const r = await api<ExportResult>('/api/photos/export', { chat });
        const text = exportText(r, chat, true);
        const name = `wechat-agent-photos-${safeFileName(r.manifest?.chat_display_name || chatName)}-${Date.now()}.json`;
        setPhotoOutput({ text, name });
        downloadJson(name, text);
        const msg = `照片记忆导出完成：${r.size || formatSize(r.bytes ?? new Blob([text]).size)}`;
        setPhotoState(msg);
        notify(msg);
      } catch (e: unknown) {
        setPhotoState(`导出失败：${errMsg(e)}`);
        throw e;
      }
    });

  const loading = page === 'database' ? dbLoading : photoLoading;
  const locked = busy !== null || loading || chatsLoading || !!directory.error || !chat;
  const spin = (key: string, icon: ReactNode): ReactNode =>
    busy === key ? <Loader2 size={14} className="dv-spin" /> : icon;

  const noChat = (
    <section className="panel">
      <Empty
        icon={chatsLoading ? <Loader2 size={28} className="dv-spin" /> : <MessagesSquare size={28} />}
        text={
          chatsLoading
            ? '正在加载群组…'
            : chats.length
              ? '请在上方选择群组。'
              : '没有可用的群目录。请先在「群组与成员」核对已识别的群，再刷新。'
        }
      />
    </section>
  );

  /* ---------- 视图：数据库 ---------- */

  const databaseView = (
    <>
      <section className="dv-stats">
        <div className="panel dv-stat">
          <HardDrive size={16} />
          <span>数据库总占用</span>
          <b>{overview ? overview.total_size || formatSize(overview.total_bytes) : '--'}</b>
        </div>
        <div className="panel dv-stat">
          <Layers size={16} />
          <span>当前群记录</span>
          <b>{overview ? fmtNumber(totalScoped) : '--'}</b>
        </div>
        <div className="panel dv-stat">
          <CheckCircle2 size={16} />
          <span>已选模块</span>
          <b>
            {selectedStats.count}
            <small>/{modules.length}</small>
          </b>
        </div>
      </section>

      <section className="panel dv-section">
        <header className="dv-head">
          <h3>
            <HardDrive size={15} />
            数据库文件
          </h3>
        </header>
        {databases.length ? (
          <div className="dv-db-grid">
            {databases.map((db, i) => (
              <div
                key={`${db.type ?? 'db'}-${i}`}
                className={`dv-db-card ${db.type === 'memory' ? 'memory' : 'ai'}`}
              >
                <strong>{db.type === 'memory' ? '原始微信记忆库' : 'AI 派生记忆库'}</strong>
                <b>{db.exists === false ? '尚未生成' : db.size || formatSize(db.bytes)}</b>
                <span className="dv-path" title={db.path}>
                  {db.path || '--'}
                </span>
                <small>当前群估算 {db.scoped_estimated_size || formatSize(db.scoped_estimated_bytes)}</small>
              </div>
            ))}
          </div>
        ) : (
          <Empty
            icon={dbLoading ? <Loader2 size={24} className="dv-spin" /> : <Database size={24} />}
            text={dbLoading || chatsLoading ? '正在读取数据库信息…' : '等待数据库信息'}
          />
        )}
      </section>

      <section className="panel dv-section">
        <header className="dv-head">
          <h3>
            <Layers size={15} />
            数据模块 <small>当前群 / 全库</small>
          </h3>
          <div className="dv-head-actions">
            <button
              type="button"
              className="btn ghost"
              disabled={!modules.length}
              onClick={() => setSelectedModules(new Set(modules.map((m) => m.key)))}
            >
              全选
            </button>
            <button
              type="button"
              className="btn ghost"
              disabled={!modules.length}
              onClick={() =>
                setSelectedModules(
                  new Set(modules.filter((m) => Number(m.scoped_rows || 0) > 0).map((m) => m.key)),
                )
              }
            >
              有数据
            </button>
            <button
              type="button"
              className="btn ghost"
              disabled={!selectedModules.size}
              onClick={() => setSelectedModules(new Set())}
            >
              清空
            </button>
          </div>
        </header>
        {moduleGroups.length ? (
          <div className="dv-groups">
            {moduleGroups.map((g) => {
              const on = g.items.filter((m) => selectedModules.has(m.key)).length;
              return (
                <div key={g.key} className={`dv-group ${g.key}`}>
                  <div className="dv-group-head">
                    <span>
                      <Database size={13} />
                      {g.label}
                      <em>
                        {on}/{g.items.length}
                      </em>
                    </span>
                    <button type="button" className="btn ghost" onClick={() => toggleGroup(g.items)}>
                      {on === g.items.length ? '取消本组' : '全选本组'}
                    </button>
                  </div>
                  <div className="dv-modules">
                    {g.items.map((m) => {
                      const checked = selectedModules.has(m.key);
                      return (
                        <label key={m.key} className={`dv-module ${checked ? 'on' : ''}`}>
                          <input type="checkbox" checked={checked} onChange={toggleModule(m.key)} />
                          <span className="dv-module-main">
                            <strong>{m.label || m.key}</strong>
                            <small>{m.table || m.key}</small>
                          </span>
                          <span className="dv-module-num">
                            <em>
                              {fmtNumber(m.scoped_rows)} / {fmtNumber(m.total_rows)}
                            </em>
                            <b>{formatSize(m.estimated_bytes)}</b>
                          </span>
                        </label>
                      );
                    })}
                  </div>
                </div>
              );
            })}
          </div>
        ) : (
          <Empty
            icon={dbLoading ? <Loader2 size={24} className="dv-spin" /> : <Layers size={24} />}
            text={dbLoading || chatsLoading ? '加载中…' : '暂无模块'}
          />
        )}
        <footer className="dv-foot">
          已选 {selectedStats.count} 个模块 · 约 {fmtNumber(selectedStats.rows)} 行 ·{' '}
          {formatSize(selectedStats.bytes)}
        </footer>
      </section>

      <div className="dv-io">
        <section className="panel dv-section dv-stack">
          <header className="dv-head">
            <h3>
              <Download size={15} />
              导出备份
            </h3>
          </header>
          <p className="dv-hint">导出「{chatName}」的记忆数据为 JSON 文件，仅生成本地下载。</p>
          <div className="dv-actions">
            <button
              type="button"
              className="btn primary"
              disabled={!chat || locked || !selectedStats.count}
              onClick={() => void exportDatabase(false)}
            >
              {spin('db-export-sel', <Download size={14} />)}
              {busy === 'db-export-sel' ? '导出中…' : `导出所选（${selectedStats.count}）`}
            </button>
            <button
              type="button"
              className="btn"
              disabled={!chat || locked || !modules.length}
              onClick={() => void exportDatabase(true)}
            >
              {spin('db-export-full', <FileJson size={14} />)}
              {busy === 'db-export-full' ? '导出中…' : '完整导出'}
            </button>
          </div>
          <OutputBox output={dbOutput} onCopy={(t) => void copyText(t)} />
          {dbState && !dbImport && <p className="dv-state">{dbState}</p>}
        </section>

        <section className="panel dv-section dv-stack">
          <header className="dv-head">
            <h3>
              <Upload size={15} />
              导入备份
            </h3>
          </header>
          <ImportBox
            label="记忆数据库"
            value={dbImport}
            state={dbImport ? dbState : ''}
            disabled={!chat || locked}
            running={busy === 'db-import'}
            onChange={setDbImport}
            onFile={(e) => void readFile(e, setDbImport)}
            onImport={() => void importBackup(false)}
          />
        </section>
      </div>
    </>
  );

  /* ---------- 视图：照片 ---------- */

  const photoView = (
    <>
      <section className="panel dv-section dv-photo-top">
        <input type="file" ref={uploadInput} hidden accept="image/png,image/jpeg,image/gif,image/webp"
          onChange={e=>{const file=e.target.files?.[0];e.target.value='';if (file) void uploadOriginal(file);}} />
        <button type="button" className="btn primary" disabled={locked||!chat||!photos||photos.chat_username!==chat} onClick={()=>uploadInput.current?.click()}>
          {spin('upload',<Upload size={15}/>)} 上传原图
        </button>
        <div className="dv-filters" role="tablist" aria-label="解析状态筛选">
          {STATUS_FILTERS.map((f) => (
            <button
              key={f.key}
              type="button"
              role="tab"
              aria-selected={photoStatus === f.key}
              className={`dv-pill ${f.key} ${photoStatus === f.key ? 'on' : ''}`}
              disabled={busy !== null}
              onClick={() => {
                setOffset(0);
                setPhotoStatus(f.key);
                setQuery('');
              }}
            >
              {f.label}
              <b>{fmtNumber(countOf(f.key))}</b>
            </button>
          ))}
        </div>
        <label className="dv-search">
          <Search size={14} />
          <input
            type="search"
            value={query}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setQuery(e.target.value)}
            placeholder="在本页搜索成员、内容或标签…"
            aria-label="搜索图片"
          />
          {query && (
            <button type="button" aria-label="清除搜索" onClick={() => setQuery('')}>
              <X size={13} />
            </button>
          )}
        </label>
      </section>

      <section className="panel dv-section dv-auto">
        <label className="dv-switch">
          <input
            type="checkbox"
            checked={autoEnabled === true}
            disabled={!chat || locked || autoEnabled === null || photos?.auto?.policy_controlled}
            onChange={(e: ChangeEvent<HTMLInputElement>) => void toggleAuto(e.target.checked)}
          />
          <span className="dv-switch-track" aria-hidden="true" />
          <span className="dv-switch-text">
            <strong>
              <Zap size={13} />
              自动解析
            </strong>
            <small>解析已入库的原图</small>
          </span>
        </label>
        <p className="dv-auto-state">
          {busy === 'auto' && <Loader2 size={12} className="dv-spin" />}
          <span>{autoText}{photos?.engine==='ocr'?' · 本地 OCR 只提取中英文文字':photos?.engine==='local_vlm'?' · 本地视觉模型':photos?.engine?' · 视觉模型解析':''}</span>
          <span>{photos?.auto?.capture?'已开启微信原图采集':'可上传照片或设置本群自动获取原图'} · <a href={'#diagnostics?tab=vision&chat='+encodeURIComponent(chatName)}>本群原图与视觉设置 ↗</a></span>
          {photoAction && <span className="dv-action">{photoAction}</span>}
        </p>
        <div className="dv-retry">
          <button
            type="button"
            className="btn"
            disabled={!autoEnabled || locked || photos?.auto?.running}
            onClick={() => void runAuto()}
          >
            {spin('auto-run', <Zap size={14} />)}立即检查本群
          </button>
          <select
            value={retryLimit}
            onChange={(e: ChangeEvent<HTMLSelectElement>) => setRetryLimit(Number(e.target.value))}
            aria-label="批量解析数量"
          >
            {[10, 20, 50, 100].map((n) => (
              <option key={n} value={n}>
                {n} 张
              </option>
            ))}
          </select>
          <button
            type="button"
            className="btn"
            disabled={!chat || locked || countOf('pending') === 0}
            onClick={() => void retry({ pendingOnly: true })}
          >
            {spin('retry-pending', <Sparkles size={14} />)}
            解析待处理
          </button>
          <button
            type="button"
            className="btn"
            disabled={!chat || locked || countOf('failed') === 0}
            onClick={() => void retry({ failedOnly: true })}
          >
            {spin('retry-failed', <RotateCcw size={14} />)}
            重试失败
          </button>
        </div>
      </section>

      <div className="dv-photo-layout">
        <section className="panel dv-section">
          <header className="dv-head">
            <h3>
              <ImageIcon size={15} />
              图片
              <small>
                {query ? `${visiblePhotos.length} / ${photoItems.length}` : `${photoItems.length} 张`}
              </small>
            </h3>
            {photoLoading && <Loader2 size={14} className="dv-spin dv-muted" />}
          </header>
          <div className="dv-gallery">
            {visiblePhotos.length ? (
              visiblePhotos.map((p) => {
                const st = statusOf(p);
                const active = p === selectedPhoto;
                const src = p.thumb_url || p.media_url;
                return (
                  <button
                    key={p.message_uid}
                    type="button"
                    className={`dv-card ${st} ${active ? 'active' : ''}`}
                    aria-pressed={active}
                    onClick={() => selectPhoto(p.message_uid)}
                  >
                    <span className="dv-thumb">
                      <PreviewImage src={src} alt={p.summary || '图片'} />
                      <i className={`dv-badge ${st}`}>
                        <StatusIcon status={st} size={10} />
                        {st === 'failed' ? '失败' : STATUS_TEXT[st]}
                      </i>
                    </span>
                    <span className="dv-card-body">
                      <strong>{p.sender_name || '未知成员'}</strong>
                      <small>
                        {fmtTime(p.create_time)}
                        {(p.media_type || p.type_label) && ` · ${p.media_type || p.type_label}`}
                      </small>
                      <span className="dv-card-sum">{p.summary || p.media_error || '等待图片解析入库'}</span>
                      {!!p.tags?.length && (
                        <span className="dv-tags">
                          {p.tags.slice(0, 3).map((t) => (
                            <span key={t}>{t}</span>
                          ))}
                        </span>
                      )}
                    </span>
                  </button>
                );
              })
            ) : (
              <Empty
                icon={photoLoading ? <Loader2 size={26} className="dv-spin" /> : <ImageOff size={26} />}
                text={photoLoading || chatsLoading ? '正在加载图片…' : query ? '没有匹配的图片' : '当前筛选没有图片'}
              />
            )}
          </div>
          {(offset > 0 || countOf(photoStatus) > PAGE_SIZE) && (
            <footer className="dv-actions">
              <button
                className="btn"
                type="button"
                disabled={locked || !offset}
                onClick={() => setOffset(offset - PAGE_SIZE)}
              >
                上一页
              </button>
              <span>第 {offset / PAGE_SIZE + 1} 页</span>
              <button
                className="btn"
                type="button"
                disabled={locked || !photoItems.length || offset + PAGE_SIZE >= countOf(photoStatus)}
                onClick={() => setOffset(offset + PAGE_SIZE)}
              >
                下一页
              </button>
            </footer>
          )}
        </section>

        <aside
          className="panel dv-section dv-detail"
          ref={(node: HTMLElement | null) => {
            detailRef.current = node;
          }}
        >
          {selectedPhoto ? (
            (() => {
              const st = statusOf(selectedPhoto);
              const details =
                selectedPhoto.details && Object.keys(selectedPhoto.details).length
                  ? JSON.stringify(selectedPhoto.details, null, 2)
                  : '';
              return (
                <>
                  <div className="dv-detail-img">
                    {selectedPhoto.media_url ? (
                      <a
                        href={selectedPhoto.media_url}
                        target="_blank"
                        rel="noreferrer"
                        title="新窗口查看原图"
                      >
                        <PreviewImage
                          src={selectedPhoto.media_url}
                          alt={selectedPhoto.summary || '图片详情'}
                        />
                      </a>
                    ) : (
                      <span className="dv-noimg">
                        <ImageOff size={22} />
                        无预览
                      </span>
                    )}
                  </div>
                  <div className="dv-detail-meta">
                    <strong>{selectedPhoto.sender_name || '未知成员'}</strong>
                    <span className={`dv-status ${st}`}>
                      <StatusIcon status={st} size={12} />
                      {st === 'success' ? '解析成功' : STATUS_TEXT[st]}
                    </span>
                    <small>
                      {fmtTime(selectedPhoto.create_time)} · {selectedPhoto.message_uid}
                    </small>
                  </div>
                  <h4>解析内容</h4>
                  <p className={`dv-text ${st === 'failed' ? 'bad' : ''}`}>
                    {selectedPhoto.summary || selectedPhoto.last_run?.error || selectedPhoto.media_error || '还没有解析内容'}
                  </p>
                  <h4>标签</h4>
                  <div className="dv-tags strong">
                    {selectedPhoto.tags?.length ? (
                      selectedPhoto.tags.map((t) => <span key={t}>{t}</span>)
                    ) : (
                      <span className="none">暂无标签</span>
                    )}
                  </div>
                  <h4>原消息文字</h4>
                  <button className="btn" type="button" onClick={()=>void copyText(chat)}>复制群标识</button>
                  <p className="dv-text">{selectedPhoto.text || '[图片消息]'}</p>
                  <details className="dv-json">
                    <summary>详情 JSON</summary>
                    <pre>{details || '暂无详细 JSON'}</pre>
                  </details>
                  <button
                    type="button"
                    className="btn primary dv-full"
                    disabled={locked}
                    onClick={() => void retry({ uid: selectedPhoto.message_uid })}
                  >
                    {spin('retry-one', <RotateCcw size={14} />)}
                    {busy === 'retry-one' ? '解析中…' : '重新解析这张'}
                  </button>
                </>
              );
            })()
          ) : (
            <Empty icon={<Sparkles size={26} />} text="选择一张图片查看解析内容" />
          )}
        </aside>
      </div>

      <details className="panel dv-section dv-backup">
        <summary>
          <FileJson size={15} />
          照片记忆备份
          <small>导出 / 导入</small>
        </summary>
        <div className="dv-io">
          <div className="dv-sub dv-stack">
            <h4>
              <Download size={14} />
              导出
            </h4>
            <p className="dv-hint">导出「{chatName}」的媒体索引和图片解析记录。JSON 文件不含原图。</p>
            <div className="dv-actions">
              <button
                type="button"
                className="btn primary"
                disabled={!chat || locked}
                onClick={() => void exportPhotos()}
              >
                {spin('photo-export', <Download size={14} />)}
                {busy === 'photo-export' ? '导出中…' : '导出照片记忆'}
              </button>
            </div>
            <OutputBox output={photoOutput} onCopy={(t) => void copyText(t)} />
            {photoState && !photoImport && <p className="dv-state">{photoState}</p>}
          </div>
          <div className="dv-sub dv-stack">
            <h4>
              <Upload size={14} />
              导入
            </h4>
            <ImportBox
              label="照片记忆"
              value={photoImport}
              state={photoImport ? photoState : ''}
              disabled={!chat || locked}
              running={busy === 'photo-import'}
              onChange={setPhotoImport}
              onFile={(e) => void readFile(e, setPhotoImport)}
              onImport={() => void importBackup(true)}
            />
          </div>
        </div>
      </details>
    </>
  );

  return (
    <div className={`panel-DataVault dv-page-${page}`}>
      <section className="panel dv-toolbar">
        <label className="dv-field">
          <span>
            <MessagesSquare size={13} />
            群组范围
          </span>
          <select value={chat} onChange={onChatChange} disabled={chatsLoading || !chats.length || busy !== null}>
            {!chat && <option value="">{chatsLoading ? '核对群组…' : directory.error ? '读取失败' : chats.length ? '选择群组' : '暂无群组'}</option>}
            {chats.map((c) => (
              <option key={c.username} value={c.username}>
                {c.display_name || c.username}
                {c.display_name &&
                chats.some((o) => o.username !== c.username && o.display_name === c.display_name)
                  ? ' · ' + c.username
                  : ''}
              </option>
            ))}
          </select>
        </label>
        <div className="dv-scope">
          <span className="dv-chip">
            {page === 'database' ? <Database size={13} /> : <ImageIcon size={13} />}
            {page === 'database' ? '记忆数据库' : '照片记忆'}
          </span>
          <small title={chatName}>{chatName}{chat.startsWith('ws_')?' · 工作台记录':''}</small>
        </div>
        <button
          type="button"
          className="btn dv-icon-btn"
          onClick={refresh}
          disabled={busy !== null || loading || chatsLoading}
          title="刷新"
          aria-label="刷新"
        >
          <RefreshCw size={15} className={loading ? 'dv-spin' : ''} />
        </button>
      </section>

      {directory.error ? (
        <section className="panel" role="alert">
          <Empty icon={<AlertTriangle size={20} />} text={`群目录读取失败，请刷新重试。 ${directory.error}`} />
        </section>
      ) : !chat && !chatsLoading ? (
        noChat
      ) : loadError ? (
        <section className="panel">
          <Empty icon={<AlertTriangle size={20} />} text={loadError} />
        </section>
      ) : page === 'database' ? (
        databaseView
      ) : (
        photoView
      )}
    </div>
  );
}
