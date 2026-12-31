//! A fresh, bounded read snapshot per attempt. Never hold either SQLite
//! transaction or a reader permit while backing off, and never expose the
//! underlying SQLite diagnostic (it may contain a path or user content).
use super::*;
use rusqlite::ErrorCode;
use std::sync::Arc;

#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Failure {
    pub code: &'static str,
    pub stage: &'static str,
}

impl Failure {
    fn at(stage: &'static str, code: &'static str) -> Self {
        Self { code, stage }
    }

    pub(super) fn database(stage: &'static str, error: &rusqlite::Error) -> Self {
        let code = match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "busy",
            Some(ErrorCode::OperationInterrupted) => "timeout",
            Some(ErrorCode::CannotOpen) => "missing",
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => "corrupt",
            Some(ErrorCode::SchemaChanged | ErrorCode::Unknown) => "schema",
            _ => match error {
                rusqlite::Error::InvalidQuery | rusqlite::Error::InvalidColumnName(_) => "schema",
                rusqlite::Error::InvalidColumnType(..)
                | rusqlite::Error::FromSqlConversionFailure(..)
                | rusqlite::Error::IntegralValueOutOfRange(..) => "data",
                _ => "unreadable",
            },
        };
        Self::at(stage, code)
    }

    pub(super) fn reason(self) -> String {
        let explain = match self.code {
            "busy" => "读写冲突",
            "missing" => "无法打开",
            "corrupt" => "完整性异常",
            "schema" => "表结构或查询异常",
            "data" => "数据格式异常",
            "timeout" => "超时",
            "capacity" => "正忙",
            "worker" => "任务已中断",
            _ => "读取异常",
        };
        format!("{}{explain}，本轮继续接话", self.stage)
    }
}

pub(super) struct ReadState {
    pub stage: &'static str,
    pub warning: Option<Failure>,
}

impl ReadState {
    pub(super) fn new() -> Self {
        Self {
            stage: "记忆库",
            warning: None,
        }
    }
}

pub(super) struct Output {
    pub context: String,
    pub items: Vec<Value>,
    pub warning: Option<Failure>,
}

fn snapshot(
    root: &std::path::Path,
    q: &Query,
    deadline: Instant,
    state: &mut ReadState,
) -> ResultList {
    // The source snapshot can change while a turn is being classified or
    // during retry backoff. Never reuse a previously valid id by title.
    if !q.title.is_empty()
        && !crate::scope::identity_at(root, &q.title).is_ok_and(|(id, _)| id == q.chat)
    {
        return Ok((String::new(), vec![]));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let open = |path: std::path::PathBuf| -> rusqlite::Result<Connection> {
        let db = Connection::open_with_flags(path, flags)?;
        db.busy_timeout(Duration::from_millis(40))?;
        db.progress_handler(2000, Some(move || Instant::now() >= deadline));
        Ok(db)
    };
    let mut ai = open(root.join("ai-memory/ai_memory.sqlite"))?;
    let a = ai.transaction()?;
    // Acquire both consistent snapshots before legacy schema inspection,
    // which otherwise maps a lock conflict to a missing-table error.
    a.query_row("PRAGMA schema_version", [], |_| Ok(()))?;
    state.stage = "群消息库";
    let mut store = open(crate::maintenance::source_path(root, &q.chat))?;
    let s = store.transaction()?;
    s.query_row("PRAGMA schema_version", [], |_| Ok(()))?;
    retrieve_checked(&a, &s, q, state)
}

fn once(root: &std::path::Path, q: &Query, deadline: Instant) -> Result<Output, Failure> {
    let mut state = ReadState::new();
    let (context, items) = snapshot(root, q, deadline, &mut state)
        .map_err(|err| Failure::database(state.stage, &err))?;
    Ok(Output {
        context,
        items,
        warning: state.warning,
    })
}

pub(super) async fn run(
    root: std::path::PathBuf,
    query: Query,
    retries: u64,
    delay_ms: u64,
) -> (u64, Result<Output, Failure>) {
    let retries = retries.min(3);
    let delay_ms = delay_ms.clamp(20, 300);
    let deadline = Instant::now() + Duration::from_millis(450 + retries * (delay_ms + 40));
    run_until(root, query, retries, delay_ms, deadline).await
}

pub(super) async fn run_until(
    root: std::path::PathBuf,
    query: Query,
    retries: u64,
    delay_ms: u64,
    deadline: Instant,
) -> (u64, Result<Output, Failure>) {
    let mut count = 0;
    let query = Arc::new(query);
    loop {
        let result = match READERS.try_acquire() {
            Ok(permit) => {
                let root = root.clone();
                let q = Arc::clone(&query);
                let worker = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    once(&root, &q, deadline)
                });
                match tokio::time::timeout_at(deadline.into(), worker).await {
                    Ok(Ok(result)) => result,
                    Ok(Err(_)) => Err(Failure::at("记忆检索", "worker")),
                    Err(_) => Err(Failure::at("记忆检索", "timeout")),
                }
            }
            Err(_) => Err(Failure::at("记忆检索", "capacity")),
        };
        if count >= retries
            || !matches!(
                &result,
                Err(Failure {
                    code: "busy" | "capacity",
                    ..
                })
            )
        {
            return (count, result);
        }
        let delay = Duration::from_millis(delay_ms);
        if Instant::now() + delay >= deadline {
            return (count, result);
        }
        count += 1;
        tokio::time::sleep(delay).await;
    }
}

#[cfg(test)]
pub(super) fn read(root: &std::path::Path, q: &Query) -> ResultList {
    snapshot(
        root,
        q,
        Instant::now() + Duration::from_secs(2),
        &mut ReadState::new(),
    )
}
