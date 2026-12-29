//! Discover existing group chats through the logged-in client's own picker.
//! Never click a contact, choose "Done", type a query, or create a chat.
use super::*;
use crate::workspace::text;
type R<T> = Result<T, String>;
const CHANGED: &str = "微信已有群列表发生变化，稍后再试";
const UNSAFE: &str = "微信有其他操作，暂停读取群目录";

impl Window {
    fn chooser(&self, d: &Value) -> R<Value> {
        let mut main = Self::parse(d)?;
        if !main.popup || main.focused {
            return Err(UNSAFE.into());
        }
        main.focused = true;
        main.popup = false;
        main.require_same(self)?;
        let mut candidates = d["windows"].as_array().ok_or(UNSAFE)?.iter().filter(|x| {
            x["mapped"] == true
                && x["id"] != self.id
                && (x["focused"] == true || x["parent"] == self.id)
        });
        let x = candidates.next().ok_or(UNSAFE)?;
        if candidates.next().is_some()
            || x["focused"] != true
            || x["parent"] != self.id
            || x["type"] != "utility"
            || x["title"] != "微信发起群聊"
            || !text(x, "app_id").eq_ignore_ascii_case("wechat")
            || !x["pid"].is_u64()
            || x["pid"].as_u64() != self.process_id()
            || x["modal"] != true
            || !x["id"].is_u64()
        {
            return Err(UNSAFE.into());
        }
        Ok(json!({"id":x["id"],"pid":x["pid"],"rect":x["rect"]}))
    }
}
fn coords(v: &Value) -> R<[i64; 4]> {
    serde_json::from_value::<[i32; 4]>(v.clone())
        .map(|a| a.map(i64::from))
        .map_err(|_| CHANGED.into())
}
fn point(popup: &Value, page: &Value, xy: &Value) -> R<[i64; 2]> {
    let [a, b, w, h] = coords(&page["root"])?;
    let [x, y, sw, sh] = coords(&popup["rect"])?;
    let u = xy[0].as_i64().ok_or(CHANGED)? - a;
    let v = xy[1].as_i64().ok_or(CHANGED)? - b;
    let scale = sw as f64 / w as f64;
    if w < 400
        || h < 300
        || w > 8192
        || h > 8192
        || sh <= 0
        || !(0.25..=8.).contains(&scale)
        || (scale - sh as f64 / h as f64).abs() > 0.015
        || !(0..w / 2).contains(&u)
        || !(48..h).contains(&v)
    {
        return Err(CHANGED.into());
    }
    Ok([x + (u * sw + w / 2) / w, y + (v * sh + h / 2) / h])
}
fn merge(names: &mut Vec<String>, page: &Value) -> R<()> {
    let next = page["rooms"]
        .as_array()
        .ok_or(CHANGED)?
        .iter()
        .map(|r| text(r, "name").to_owned())
        .collect::<Vec<_>>();
    if next.iter().any(|s| validate_name(s).is_err()) {
        return Err(CHANGED.into());
    }
    if names.is_empty() {
        *names = next;
        return Ok(());
    }
    if names == &next {
        return Ok(());
    }
    let mut valid = (2..=names.len().min(next.len())).filter(|&n| names.ends_with(&next[..n]));
    let n = valid.next().ok_or(CHANGED)?;
    if valid.next().is_some() || n == next.len() {
        return Err(CHANGED.into());
    }
    names.extend_from_slice(&next[n..]);
    Ok(())
}
impl Endpoint {
    async fn chooser_tool(&self, pin: &Window, popup: &Value, cmd: Value) -> R<()> {
        if pin.chooser(&self.request("/desktop", None).await?)? != *popup {
            return Err(CHANGED.into());
        }
        if self.request("/tool", Some(cmd)).await?["failed"] != false {
            return Err(CHANGED.into());
        }
        Ok(())
    }
    async fn chooser_page(&self, pin: &Window, popup: &Value) -> R<Value> {
        let q = json!({"kind":"catalog","pid":popup["pid"]});
        let v = crate::native_admin::popup(&q).await?;
        if v["ok"] != true || pin.chooser(&self.request("/desktop", None).await?)? != *popup {
            return Err(CHANGED.into());
        }
        Ok(v)
    }
    async fn read_picker(
        &self,
        pin: &Window,
        popup: &Value,
        select: Option<&str>,
    ) -> R<Vec<String>> {
        let first = self.chooser_page(pin, popup).await?;
        if first["rooms"] != json!([]) {
            return Err(CHANGED.into());
        }
        let at = point(popup, &first, &first["header"])?;
        if first != self.chooser_page(pin, popup).await? {
            return Err(CHANGED.into());
        }
        self.chooser_tool(pin, popup, json!({"name":"click","arguments":{"at":at}}))
            .await?;
        let mut rooms = vec![];
        let started = tokio::time::Instant::now();
        for _ in 0..64 {
            sleep(Duration::from_millis(160)).await;
            let page = self.chooser_page(pin, popup).await?;
            let head = rooms.is_empty();
            if head && page["header"] != first["header"] {
                return Err(CHANGED.into());
            }
            merge(&mut rooms, &page)?;
            if let Some(name) = select {
                let mut matches = page["rooms"]
                    .as_array()
                    .ok_or(CHANGED)?
                    .iter()
                    .filter(|v| v["name"] == name && !v["point"].is_null());
                if let Some(row) = matches.next() {
                    if matches.next().is_some() || rooms.iter().filter(|s| *s == name).count() != 1
                    {
                        return Err(CHANGED.into());
                    }
                    let at = point(popup, &page, &row["point"])?;
                    if self.chooser_page(pin, popup).await? != page {
                        return Err(CHANGED.into());
                    }
                    self.chooser_tool(pin, popup, json!({"name":"click","arguments":{"at":at}}))
                        .await?;
                    return Ok(rooms);
                }
            } else if page["end"] == true && !rooms.is_empty() {
                if self.chooser_page(pin, popup).await? != page {
                    return Err(CHANGED.into());
                }
                return Ok(rooms);
            }
            if rooms.is_empty() || started.elapsed() > Duration::from_secs(6) {
                break;
            }
            let at = point(popup, &page, &page["scroll"])?;
            self.chooser_tool(
                pin,
                popup,
                json!({"name":"scroll","arguments":{"at":at,"direction":"down","amount":3}}),
            )
            .await?;
        }
        Err("微信已有群列表没有完整展开".into())
    }
}
impl Desktop {
    pub(crate) async fn poll_snapshot(&self) -> R<Value> {
        let ep = self.endpoint()?;
        let initial = {
            let _r = self.lock.read().await;
            ep.frame(None).await?
        };
        let Some(at) = initial.return_tab else {
            return Ok(initial.summary());
        };
        let _w = self.lock.write().await;
        sleep(Duration::from_millis(180)).await;
        let checked = ep.frame(Some(&initial.window)).await?;
        if checked.return_tab != Some(at) {
            return Ok(checked.summary());
        }
        ep.tool(&initial.window, "click", json!({"at":at})).await?;
        sleep(Duration::from_millis(160)).await;
        Ok(ep.frame(Some(&initial.window)).await?.summary())
    }

    pub(crate) async fn catalog(&self, before: &Value, select: Option<&str>) -> R<Vec<String>> {
        let _w = self.lock.write().await;
        let ep = self.endpoint()?;
        let frame = ep.frame(None).await?;
        if !frame.switchable() || frame.summary() != *before {
            return Err(UNSAFE.into());
        }
        let pin = &frame.window;
        ep.tool(pin, "key", json!({"keys":"Ctrl+n"})).await?;
        let mut popup = None;
        for ms in [120, 150, 250, 500] {
            sleep(Duration::from_millis(ms)).await;
            if let Ok(p) = pin.chooser(&ep.request("/desktop", None).await?) {
                popup = Some(p);
                break;
            }
        }
        let p = popup.ok_or(UNSAFE)?;
        let outcome = ep.read_picker(pin, &p, select).await;
        if outcome.is_err() || select.is_none() {
            ep.chooser_tool(pin, &p, json!({"name":"key","arguments":{"keys":"Escape"}}))
                .await?;
        }
        for ms in [120, 180, 260, 400] {
            sleep(Duration::from_millis(ms)).await;
            let Ok(now) = ep.frame(Some(pin)).await else {
                continue;
            };
            outcome.as_ref().map_err(Clone::clone)?;
            if let Some(chat) = select {
                if now.require_group(chat).is_ok() {
                    now.require_empty()?;
                    return outcome;
                }
            } else if now.switchable() && now.summary()["active"] == before["active"] {
                return outcome;
            }
        }
        if select.is_some() && outcome.is_ok() && ep.chooser_page(pin, &p).await.is_ok() {
            ep.chooser_tool(pin, &p, json!({"name":"key","arguments":{"keys":"Escape"}}))
                .await?;
        }
        Err(UNSAFE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_owned_chooser_and_bound_clicks_to_list() {
        let mut d = json!({"wm":true,"windows":[{"id":4,"pid":600,"app_id":"wechat","title":"微信","mapped":true,"focused":true,"rect":[0,0,3440,1174],"scale":1}]});
        let pin = Window::parse(&d).unwrap();
        d["windows"][0]["focused"] = json!(false);
        d["windows"].as_array_mut().unwrap().push(json!({"id":10,"parent":4,"mapped":true,"type":"utility","modal":true,"focused":true,"app_id":"wechat","title":"微信发起群聊","pid":600,"rect":[0,0,903,703]}));
        let w = pin.chooser(&d).unwrap();
        let p = json!({"root":[0,0,722,562]});
        assert_eq!(point(&w, &p, &json!([161, 83])).unwrap(), [201, 104]);
        assert!(point(&w, &p, &json!([454, 522])).is_err());
        d["windows"][1]["pid"] = json!(7);
        assert!(pin.chooser(&d).is_err());
    }
    #[test]
    fn pages_must_align() {
        let mut names = vec!["甲".into(), "乙".into(), "丙".into()];
        merge(
            &mut names,
            &json!({"rooms":[{"name":"乙"},{"name":"丙"},{"name":"丁"}]}),
        )
        .unwrap();
        assert_eq!(names.len(), 4);
        assert!(merge(&mut names, &json!({"rooms":[{"name":"其他"}]})).is_err());
    }
}
