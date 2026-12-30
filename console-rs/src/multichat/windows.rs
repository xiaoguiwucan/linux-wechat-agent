use super::*;

impl Scheduler {
    pub(super) fn window_frame(&self, frame: &Value) -> bool {
        frame["detached_verified"] == true
            && usable(frame)
            && self
                .windows
                .get(text(frame, "active"))
                .is_some_and(|w| !w.paused && w.window == frame["window_id"].as_u64())
    }

    pub(super) fn observe(&mut self, frame: &Value, rules: &[Rule]) {
        let all = frame["detached"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if all.is_empty()
            && !self.windows.is_empty()
            && !source_ready(frame)
            && self.window == frame["window_id"].as_u64()
            && frame["signed_out"] != true
        {
            // A blocked main tree can temporarily hide the window inventory.
            // Do not replace any per-room cursor with the main tab's text.
            self.pause(rules, "微信窗口暂不可用，保留各群读取位置");
            for source in self.windows.values_mut() {
                source.paused = true;
            }
            return;
        }
        if all.is_empty() || frame["signed_out"] == true {
            self.windows.clear();
            self.observe_single(frame, rules);
            return;
        }
        let mut main = Vec::new();
        let mut separate = Vec::new();
        // A main tab can be hidden for hours while detached windows are
        // sampled normally. Expire by each window's last successful read.
        let same_login = self.window == frame["window_id"].as_u64();
        let now = self.now();
        for rule in rules {
            let mut matching = all
                .iter()
                .filter(|w| w["active"] == rule.chat && w["detached_verified"] == true);
            let Some(window) = matching.next() else {
                // A popup may hide just one detached tree. Keep its old
                // cursor separate while the other rooms continue polling.
                if same_login && !source_ready(frame) {
                    if let Some(mut child) = self.windows.remove(&rule.chat) {
                        if let Some(slot) = self.chats.remove(&rule.chat) {
                            child.chats.insert(rule.chat.clone(), slot);
                        }
                        child.pause(std::slice::from_ref(rule), "等待独立群窗恢复，保留读取位置");
                        separate.push((rule.chat.clone(), child));
                        continue;
                    }
                }
                main.push(rule.clone());
                continue;
            };
            let mut child = self.windows.remove(&rule.chat).unwrap_or_default();
            if !same_login
                || (!child.paused
                    && child
                        .sampled
                        .is_some_and(|at| now.saturating_duration_since(at) >= GRACE))
            {
                child = Box::default();
            }
            #[cfg(test)]
            {
                child.clock = self.clock;
            }
            if let Some(slot) = self.chats.remove(&rule.chat) {
                child.chats.insert(rule.chat.clone(), slot);
            }
            // An ambiguous window, a draft or a floating search panel takes
            // this room out of rotation, never redirects it to the main tab.
            let shared_block = rule.policy["room_isolation"] == false
                && (frame["popup"] == true
                    || frame["draft"] == true
                    || frame["searching"] == true
                    || window["desktop_read_only"] == true);
            if matching.next().is_some() || shared_block || !usable(window) || !source_ready(window)
            {
                // A temporary draft/popup is not a new login. Leave the last
                // safe transcript and independent feed untouched. A window
                // change or prolonged outage will establish a new baseline.
                if child.window != window["window_id"].as_u64() || window["signed_out"] == true {
                    child = Box::default();
                    child.window = window["window_id"].as_u64();
                }
                child.pause(
                    std::slice::from_ref(rule),
                    "独立群窗口正在操作或无法唯一确认",
                );
            } else {
                child.observe_single(window, std::slice::from_ref(rule));
            }
            separate.push((rule.chat.clone(), child));
        }
        self.windows.clear();
        self.observe_single(frame, &main);
        for (chat, mut child) in separate {
            if let Some(mut slot) = child.chats.remove(&chat) {
                if slot.status == "正在监听当前群" {
                    slot.status = "正在监听独立群窗口";
                }
                self.chats.insert(chat.clone(), slot);
            }
            self.windows.insert(chat, child);
        }
    }
}
