use super::{Endpoint, Frame, Window};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::time::{sleep, Duration};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Quote {
    pub sender: String,
    pub text: String,
}
impl Quote {
    pub(super) fn matches(&self, label: &str) -> bool {
        [" : ", " ： "]
            .into_iter()
            .any(|sep| label == format!("引用 {} 的消息{}{}", self.sender, sep, self.text))
    }
}
impl Endpoint {
    pub(super) async fn prepare_quote(
        &self,
        pin: &Window,
        q: &Quote,
        check: &impl Fn(&Frame) -> Result<(), String>,
    ) -> Result<Frame, String> {
        self.open_card(pin, q, check, false).await
    }
    pub(super) async fn open_card(
        &self,
        pin: &Window,
        q: &Quote,
        check: &impl Fn(&Frame) -> Result<(), String>,
        author_only: bool,
    ) -> Result<Frame, String> {
        let path = format!("/window/{}/tree", pin.id);
        let payload = self.request(&path, None).await?;
        let start = self.project(pin, &payload).await?;
        check(&start)?;
        let (at, query) = if author_only {
            start.author_point(&payload, q)?
        } else {
            start.quote_point(&payload, q)?
        };
        self.tool(pin, "click", json!({"at":at,"button":"right"}))
            .await?;
        sleep(Duration::from_millis(90)).await;
        let action = async {
            #[cfg(not(test))]
            let out = crate::native_admin::popup(&query).await?;
            #[cfg(test)]
            let out = self.request("/test-popup", Some(query.clone())).await?;
            let point = start.menu_point(&query, &out)?;
            self.tool(pin, "click", json!({"at":point})).await
        }
        .await;
        if let Err(e) = action {
            if let Ok(f) = self.frame(Some(pin)).await {
                if check(&f).is_ok() && f.require_empty().is_ok() && !f.editor_focused() {
                    let _ = self.tool(pin, "key", json!({"keys":"Escape"})).await;
                }
            }
            return Err(e);
        }
        for ms in [75, 140, 250] {
            sleep(Duration::from_millis(ms)).await;
            let f = self.frame(Some(pin)).await?;
            check(&f)?;
            if ((!author_only && f.empty_card(q))
                || (author_only && f.author_of_card(&q.text).is_some()))
                && f.editor_focused()
            {
                return Ok(f);
            }
            if f.require_empty().is_err() && f.remove_point().is_none() {
                break;
            }
        }
        Err("未能核对微信原生引用的作者和原文，未发送，请检查引用栏".into())
    }
}
