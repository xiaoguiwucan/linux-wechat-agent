//! Share model work, never the sender, message row, file or delivery.
//! This index is deliberately scoped to the resolved group and service.
use super::*;
use std::sync::{Arc, LazyLock, Weak};
use tokio::sync::Mutex as AsyncMutex;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    chat: String,
    pub(super) sha: String,
    pub(super) model: String,
    pub(super) prompt: String,
}

impl Key {
    pub(super) fn new(chat: &str, settings: &Value, bytes: &[u8]) -> Result<Self, String> {
        let model = if use_local_ocr(settings) {
            "本地 OCR".to_owned()
        } else {
            crate::skills::vision_model(settings)?
        };
        let profile = if !use_local_ocr(settings)
            && (settings["use_active_profile"] == true || !sv(settings, "profile_id").is_empty())
        {
            Some(crate::native_admin::config()?)
        } else {
            None
        };
        Self::from_config(chat, settings, bytes, model, profile.as_ref())
    }

    fn from_config(
        chat: &str,
        settings: &Value,
        bytes: &[u8],
        model: String,
        cfg: Option<&Value>,
    ) -> Result<Self, String> {
        if chat.is_empty() || model.is_empty() || bytes.is_empty() {
            return Err("缺少群组、图片或模型标识".into());
        }
        let mut prompt = queue::key(settings, bytes);
        if let Some(cfg) = cfg {
            // Linked services can change endpoint while keeping their model
            // name. Do not save credentials or hash entire user profiles.
            let id = if settings["use_active_profile"] == true {
                sv(cfg, "active_llm_profile_id")
            } else {
                sv(settings, "profile_id")
            };
            let provider = cfg["llm_profiles"]
                .as_array()
                .and_then(|values| values.iter().find(|p| !id.is_empty() && p["id"] == id))
                .ok_or("关联图片模型配置已变化")?;
            if sv(provider, "model") != model {
                return Err("关联图片模型已变化".into());
            }
            prompt = crate::store::hash(&json!([prompt, id, provider["base_url"]]).to_string());
        }
        Ok(Self {
            chat: chat.into(),
            sha: format!("{:x}", Sha256::digest(bytes)),
            model,
            prompt,
        })
    }

    pub(super) fn queue_id(&self) -> String {
        format!(
            "content:{}",
            crate::store::hash(&json!([self.sha, self.model, self.prompt]).to_string())
        )
    }

    // Ordered by timestamp, and prefer an exact message binding. Invalid
    // rows must not become successful results simply because bytes match.
    pub(super) fn find(&self, db: &Connection, uid: &str) -> Result<Option<Caption>, String> {
        let mut statement = db
            .prepare(
                "SELECT message_uid, summary, details_json FROM image_understanding_cache
             WHERE chat_username=?1 AND media_sha256=?2 AND model=?3 AND prompt_hash=?4
             AND message_uid<>''
             ORDER BY (message_uid=?5) DESC, updated_at DESC LIMIT 8",
            )
            .map_err(db_err)?;
        let mut found = statement
            .query(params![self.chat, self.sha, self.model, self.prompt, uid])
            .map_err(db_err)?;
        while let Some(row) = found.next().map_err(db_err)? {
            let summary = txt(row, 1);
            if stale_summary(&summary) || summary.chars().count() > 4096 {
                continue;
            }
            // Only the model-derived fields may cross messages.
            let tags = serde_json::from_str::<Value>(&txt(row, 2))
                .ok()
                .map(|details| str_list(&details["tags"]))
                .unwrap_or_default();
            return Ok(Some(Caption {
                summary,
                tags,
                elapsed: 0,
                origin: Origin::Cache(txt(row, 0)),
            }));
        }
        Ok(None)
    }
}

#[derive(Clone)]
pub(super) enum Origin {
    Cache(String),
    Model,
    Concurrent,
}
#[derive(Clone)]
pub(super) struct Caption {
    pub(super) summary: String,
    pub(super) tags: Vec<String>,
    pub(super) elapsed: i64,
    pub(super) origin: Origin,
}
impl Caption {
    pub(super) fn bind(
        &self,
        db: &mut Connection,
        key: &Key,
        m: &MediaRow,
        mime: &str,
        elapsed_ms: i64,
    ) -> Result<Value, String> {
        if key.chat != m.chat || m.uid.is_empty() || m.status != "ready" {
            return Err("不能把图片摘要绑定到其他群或无效消息".into());
        }
        let method = match &self.origin {
            Origin::Cache(id) if id == &m.uid => "message_cache",
            Origin::Cache(_) => "same_group_content",
            Origin::Concurrent => "same_group_inflight",
            Origin::Model => "direct_media_message",
        };
        let cached = method != "direct_media_message";
        let details = json!({
            "elapsed_ms":elapsed_ms,"cached":cached,
            "prompt_hash":key.prompt, "tags":self.tags, "resolve_method":method,"media_sha256":key.sha,
            "llm":{"model":key.model,"elapsed_ms":self.elapsed},
            "media":{"message_uid":m.uid,"type_label":m.type_label,"media_type":m.media_type,
                "media_path":m.media_path,"mime_type":mime,"width":m.width,"height":m.height,"status":m.status}
        });
        if method != "message_cache" {
            save_cache(db, m, &self.summary, &details, &key.model, &key.sha)?;
        }
        Ok(json!({"ok":true,"message_uid":m.uid,"chat_username":m.chat,
            "analysis_status":"success","summary":self.summary,"tags":self.tags,
            "model":key.model,"cached":cached,"elapsed_ms":elapsed_ms,"model_elapsed_ms":self.elapsed,
            "resolve_method":method,"details":compact_details(&details)}))
    }
}

// A short-lived result is shared only by callers already in flight.
// Cancellation drops the async lock, leaving the next waiter free to run.
type ResultSlot = AsyncMutex<Option<Result<Caption, String>>>;
static REQUESTS: LazyLock<Mutex<HashMap<Key, Weak<ResultSlot>>>> = LazyLock::new(Default::default);
pub(super) struct Request(Arc<ResultSlot>);
impl Request {
    pub(super) fn join(key: &Key) -> Self {
        let mut map = REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, v| v.strong_count() != 0);
        if let Some(slot) = map.get(key).and_then(Weak::upgrade) {
            return Self(slot);
        }
        let slot = Arc::new(ResultSlot::default());
        map.insert(key.clone(), Arc::downgrade(&slot));
        Self(slot)
    }
    pub(super) async fn once(
        &self,
        compute: impl std::future::Future<Output = Result<Caption, String>>,
    ) -> Result<Caption, String> {
        let mut result = self.0.lock().await;
        if let Some(done) = result.as_ref() {
            let mut reused = done.clone()?;
            reused.elapsed = 0;
            reused.origin = Origin::Concurrent;
            return Ok(reused);
        }
        let value = compute.await;
        *result = Some(value.clone());
        if value.is_err() {
            // Existing waiters observe the failed attempt. A later re-send
            // may start a new one immediately, even before they unwind.
            let failed = Arc::downgrade(&self.0);
            REQUESTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|_, slot| !Weak::ptr_eq(slot, &failed));
        }
        value
    }
}

#[cfg(test)]
mod tests;
