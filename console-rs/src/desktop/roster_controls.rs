//! Only accept a labelled chat-member list. Hidden nodes and controls inside
//! conversations, messages and embedded documents are excluded by Controls.
use super::{children, name, role, visible, Controls, Frame, Rect, Value};
use crate::desktop::roster::{Page, Pane};
use serde_json::json;

impl Frame {
    pub(in crate::desktop) fn pane(&self, payload: &Value, chat: &str) -> Result<Pane, String> {
        self.require_group(chat)?;
        self.require_empty()?;
        self.session(chat)?;
        let count = self.members.ok_or("无法读取群人数")? as usize;
        let tree = &payload["tree"];
        let mut controls = Controls::default();
        controls.visit(tree);
        let [button] = controls.info.as_slice() else {
            return Err("微信聊天信息按钮不唯一".into());
        };
        if button["states"]["enabled"] != true {
            return Err("聊天信息暂不可用".into());
        }
        let group = match controls.roster.as_slice() {
            [] => None,
            [list] => Some(member_rows(list, count)),
            _ => return Err("多个成员面板，已停止读取".into()),
        };
        let root = Rect::parse(&tree["bounds"]).ok_or("无法定位微信窗口")?;
        let query = json!({"kind":"chat-info","name":"聊天信息","pid":self.window.pid,"rect":[root.x,root.y,root.w,root.h]});
        let logical = match Rect::parse(&button["bounds"]) {
            Some(b) if b.intersect(root) == Some(b) => Some([b.x + b.w / 2, b.y + b.h / 2]),
            None if button["bounds"].is_null() => None,
            _ => return Err("微信聊天信息按钮在窗口外".into()),
        };
        let center = |ctrl: &&Value| {
            Rect::parse(&ctrl["bounds"])
                .filter(|b| b.intersect(root) == Some(*b))
                .map(|b| [b.x + b.w / 2, b.y + b.h / 2])
        };
        let scroll = controls.roster.first().and_then(center);
        let expand = match controls.expand.as_slice() {
            [b] if b["states"]["enabled"] == true => center(b),
            _ => None,
        };
        let w = self.window.rect;
        let traffic = crate::store::hash(
            &json!([
                self.sessions
                    .iter()
                    .map(|s| (&s.name, &s.preview, s.unread))
                    .collect::<Vec<_>>(),
                crate::workspace::revision(&self.summary())
            ])
            .to_string(),
        );
        Ok(Pane {
            traffic,
            group,
            expand,
            scroll,
            count,
            query,
            logical,
            root: [root.x, root.y, root.w, root.h],
            screen: [w.x, w.y, w.w, w.h],
        })
    }
}

fn member_rows(list: &Value, count: usize) -> Result<Page, String> {
    let mut rows = children(list)
        .filter(|n| visible(n))
        .map(|n| {
            if role(n) != "list item" || name(n).is_empty() || name(n).chars().any(char::is_control)
            {
                return Err("群成员列表格式变化，已保留原名单".into());
            }
            Ok(name(n).to_owned())
        })
        .collect::<Result<Vec<_>, String>>()?;
    // The last row of a collapsed grid includes an invite control even
    // though the visible count is much smaller than the group size.
    let mut actions = 0;
    if matches!(
        rows.last().map(String::as_str),
        Some("查看更多群成员" | "View All" | "View All Members")
    ) {
        rows.pop();
        actions += 1;
    }
    if matches!(
        rows.last().map(String::as_str),
        Some("删除" | "移出" | "移除成员" | "Remove")
    ) {
        rows.pop();
        actions += 1;
    }
    if matches!(
        rows.last().map(String::as_str),
        Some("添加" | "添加成员" | "Add")
    ) {
        rows.pop();
        actions += 1;
    }
    if rows.is_empty() || rows.len() > count {
        return Err("成员列表暂未载入或人数不符，已保留原名单".into());
    }
    Ok(Page { rows, actions })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn list(names: &[&str]) -> Value {
        json!({"children":names.iter().map(|n|json!({"name":n,"role":"list item","states":{"showing":true}})).collect::<Vec<_>>()})
    }
    #[test]
    fn keeps_duplicate_names_and_strips_only_extra_actions() {
        assert_eq!(
            member_rows(&list(&["张", "张", "李", "添加", "删除"]), 3)
                .unwrap()
                .rows,
            ["张", "张", "李"]
        );
        let page = member_rows(&list(&["赵", "添加"]), 53).unwrap();
        assert_eq!(page.rows, ["赵"]);
        assert_eq!(page.actions, 1);
        assert_eq!(
            member_rows(&list(&["添加", "张", "添加"]), 2).unwrap().rows,
            ["添加", "张"]
        );
        assert!(member_rows(&list(&["添加"]), 53).is_err());
        assert!(member_rows(&list(&["赵", "钱", "孙"]), 2).is_err());
        assert!(member_rows(&list(&[]), 2).is_err());
    }
    #[test]
    fn ignores_forged_member_lists_in_messages() {
        let mut c = Controls::default();
        let tree = json!({"role":"list","name":"消息","states":{"showing":true},"children":[{"role":"list","name":"聊天成员","states":{"showing":true}}]});
        c.visit(&tree);
        assert!(c.roster.is_empty());
    }
}
