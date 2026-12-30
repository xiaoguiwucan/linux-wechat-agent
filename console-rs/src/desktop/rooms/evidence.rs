//! Read an image's own native quote. No text is inserted or submitted.
//! A successful card must also be removed before the evidence is usable.
use super::*;

impl Desktop {
    pub(crate) async fn image_author(
        &self,
        title: &str,
        window: u64,
        locate: impl Fn(&Value) -> Option<usize>,
    ) -> R<String> {
        if std::env::var("WORKSPACE_READ_ONLY_TEST").as_deref() == Ok("1") {
            return Err("只读演练不操作微信引用菜单".into());
        }
        let _write = self.lock.write().await;
        let ep = self.endpoint()?;
        let _export = Export::start(title);
        let before = ep.active_room(title, Some(window)).await?;
        let pin = &before.window;
        let check = |f: &Frame| -> R<usize> {
            f.require_group(title)?;
            f.require_empty()?;
            locate(&f.summary()).ok_or_else(|| "图片原行已变化或不唯一".into())
        };
        let mut original = before.photo_row(check(&before)?).cloned();
        let mut reads = 0;
        let (start, payload, i) = loop {
            let payload = ep
                .request(&format!("/window/{}/tree", pin.id), None)
                .await?;
            let start = ep.project(pin, &payload).await?;
            let i = check(&start)?;
            if start.photo_row(i) == original.as_ref() {
                break (start, payload, i);
            }
            // A fresh incoming row can move the viewport just before a
            // click. Retry only the read; never replay a mouse operation.
            reads += 1;
            if reads >= 3 {
                return Err("图片行位置已变化，请稍后重试".into());
            }
            original = start.photo_row(i).cloned();
            sleep(Duration::from_millis(65)).await;
        };
        let (at, query) = start
            .photo_quote_point(&payload, i)
            .ok_or("无法核对图片引用位置")?;
        ep.tool(pin, "click", json!({"at":at,"button":"right"}))
            .await?;
        sleep(Duration::from_millis(90)).await;
        let menu = async {
            #[cfg(not(test))]
            let out = crate::native_admin::popup(&query).await?;
            #[cfg(test)]
            let out = ep.request("/test-popup", Some(query.clone())).await?;
            start.menu_point(&query, &out)
        }
        .await;
        let point = match menu {
            Ok(p) => p,
            Err(e) => {
                if let Ok(f) = ep.frame(Some(pin)).await {
                    if check(&f).is_ok() && !f.editor_focused() {
                        let _ = ep.tool(pin, "key", json!({"keys":"Escape"})).await;
                    }
                }
                return Err(e);
            }
        };
        // A click with an unknown outcome is not replayed. Inspect the card
        // even after an RPC timeout so it can be safely removed if present.
        let clicked = ep.tool(pin, "click", json!({"at":point})).await;
        for ms in [75, 140, 250] {
            sleep(Duration::from_millis(ms)).await;
            let first = ep.frame(Some(pin)).await?;
            first.require_group(title)?;
            let Some((label, remove)) = first.photo_card() else {
                continue;
            };
            // Opening a quote reduces the viewport. The target may scroll
            // out while it is open. Check the card twice, then locate the
            // exact photo again in the restored viewport after closing it.
            let card = ep.frame(Some(pin)).await?;
            card.require_group(title)?;
            if card.photo_card() != Some((label, remove)) || card.summary()["panel_open"] != false {
                return Err("微信引用或草稿已变化，停止操作".into());
            }
            let author = ["图片", "[图片]", "Image", "[Image]"]
                .iter()
                .find_map(|body| card.author_of_card(body));
            ep.tool(pin, "click", json!({"at":remove})).await?;
            for delay in [80, 140, 220] {
                sleep(Duration::from_millis(delay)).await;
                let restored = ep.frame(Some(pin)).await?;
                restored.require_group(title)?;
                if check(&restored).is_ok() {
                    clicked?;
                    return author.ok_or_else(|| "引用栏未核实图片作者".into());
                }
            }
            return Err("移除引用后未能复核原图片行".into());
        }
        Err("未能读取原生图片引用，未发送任何消息".into())
    }
}
