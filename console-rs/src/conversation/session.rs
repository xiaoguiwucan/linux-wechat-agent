//! Rebuild the most recent exchange from ordered, group-scoped records.
//! There is no independent conversation cache to lose on a restart. The
//! addressee and the subject are separate: a conversational question can
//! change subject while still being addressed to the same participant.
use super::{
    enabled,
    language::{self, Call, Relation},
    number, recent, stage, task, text,
};
use serde_json::{json, Value};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Link {
    Answered,
    PendingAssistant,
    PendingGroup,
    Idle,
    Closed,
    Interrupted,
    Expired,
}
pub(super) struct Session<'a> {
    pub link: Link,
    question: &'a str,
    answer: &'a str,
    pub task: Option<task::Task>,
    pub transition: bool,
}

impl<'a> Session<'a> {
    fn inactive(link: Link) -> Self {
        Self {
            link,
            question: "",
            answer: "",
            task: None,
            transition: false,
        }
    }
    pub fn from_input(cfg: &Value, input: &'a Value, current: &task::Input) -> Self {
        let sender = text(input, "sender").trim();
        let rows = recent(input);
        if input["interrupted"] == true {
            return Self::inactive(Link::Interrupted);
        }
        let followup = number(cfg, "followup_seconds", 120);
        if followup == 0 || rows.is_empty() {
            return Self::inactive(Link::Idle);
        }
        let sessions = enabled(cfg, "session_enabled", true);
        let social = number(cfg, "session_seconds", 180);
        let pending = number(cfg, "pending_seconds", 300);
        let body = text(input, "text").trim();
        let cross_topic = sessions && enabled(cfg, "cross_topic", true);
        let binding = text(input, "self_mention");
        let mut younger = 0;
        let mut answer = "";
        let mut answer_age = None;
        let mut supplements = 0;
        for (index, r) in rows.iter().rev().enumerate() {
            let Some(age) = r["age_seconds"].as_u64() else {
                return Self::inactive(Link::Interrupted);
            };
            let msg = text(r, "text").trim();
            if age < younger
                || msg.is_empty()
                || r["interrupted"] == true
                || (!text(r, "chat").is_empty() && r["chat"] != input["chat"])
                || !r["is_self_message"].is_boolean()
            {
                return Self::inactive(Link::Interrupted);
            }
            // A confirmed answer starts the follow-up clock. The time spent
            // generating it must not shorten the user's window. The original
            // question still has to be ordered and inside the hard reset.
            if stage(cfg, Some(age)) == "reset" {
                return Self::inactive(Link::Expired);
            }
            younger = age;
            if r["is_self_message"] == true {
                if index != 0 || matches!(text(r, "decision"), "failed" | "uncertain" | "draft") {
                    return Self::inactive(Link::Interrupted);
                }
                answer = msg;
                answer_age = Some(age);
                continue;
            }
            // Older scored replies sometimes retained the state of the
            // previous conversation. Only a confirmed, adjacent automatic
            // answer to that member can supersede this stale state.
            let confirmed_active = !answer.is_empty()
                && r["decision"] == "reply"
                && r["lane"] == "active"
                && rows.last().is_some_and(|a| a["lane"] == "active");
            if r["sender"] != sender
                || r["addressee"] == "other"
                || r["decision"] == "ignore"
                || (r["session_state"] == "interrupted" && !confirmed_active)
            {
                return Self::inactive(Link::Interrupted);
            }
            let call = language::identify(cfg, msg, binding, &[], sender);
            // A native mention badge only lives on the original incoming
            // message. A later read may no longer supply its binding. Reuse
            // the verified prior addressee, never its priority for this turn.
            let prior_direct = binding.is_empty()
                && r["lane"] == "direct"
                && r["addressee"] == "assistant"
                && r["decision"] == "reply";
            if call == Call::Other && !prior_direct {
                return Self::inactive(Link::Interrupted);
            }
            if (r["session_state"] == "closed" && !confirmed_active)
                || (call == Call::None && language::ending(msg))
            {
                return Self::inactive(Link::Closed);
            }
            // An inferred, unanswered exchange has weaker evidence. Never
            // promote it to a direct mention or transfer a group's request
            // into the less restrictive passive lane.
            let link = if !answer.is_empty() {
                Link::Answered
            } else if !sessions {
                return Self::inactive(Link::Idle);
            } else if matches!(call, Call::Direct | Call::AliasAt | Call::Alias)
                || (matches!(text(r, "lane"), "direct" | "passive")
                    && r["addressee"] == "assistant")
            {
                Link::PendingAssistant
            } else if language::public_help(msg)
                || (r["help_request"] == true && r["addressee"] == "group")
            {
                Link::PendingGroup
            } else if supplements < 3
                && (language::supplement(msg) || r["session_state"] == "pending")
            {
                supplements += 1;
                continue;
            } else {
                return Self::inactive(Link::Idle);
            };
            // Determine the anchor *before* choosing a clock. A plain silent
            // remark never becomes an expired question. Timers run from the
            // last confirmed reply, or from the incoming anchor if unanswered.
            let since = answer_age.unwrap_or(age);
            let prior = if task::available(cfg) {
                task::Task::restore(cfg, r, binding, call)
            } else {
                None
            };
            let same_task = prior.as_ref().is_some_and(|task| {
                !current.public
                    && !language::social_question(body)
                    && !language::greeting(body)
                    && (task.related(body, current)
                        || (current.goal.is_none()
                            && !current.implicit
                            && language::relation(body, msg, answer, true) == Relation::Same))
            });
            let transition = cross_topic
                && link == Link::Answered
                && since <= social
                && !current.public
                && (current.goal.is_some() || current.implicit);
            let window = if same_task {
                number(cfg, "task_seconds", 600)
            } else if link != Link::Answered {
                pending
            } else if cross_topic
                && (language::social_question(body) || current.goal.is_some() || current.implicit)
            {
                social
            } else {
                followup
            };
            if window == 0 {
                return Self::inactive(Link::Idle);
            }
            if since > window {
                return Self::inactive(Link::Expired);
            }
            return Self {
                link,
                question: msg,
                answer,
                task: prior.filter(|_| same_task),
                transition,
            };
        }
        Self::inactive(Link::Idle)
    }

    pub fn describe(&self, out: &mut Value) {
        let (state, why) = match self.link {
            Link::Answered => ("idle", "上一轮已回复，等待同一成员承接"),
            Link::PendingAssistant => ("pending", "同一成员之前的提问还未收到答复"),
            Link::PendingGroup => ("pending", "群内的公开求助还未收到答复"),
            Link::Idle => ("idle", "没有可承接的上轮对话"),
            Link::Closed => ("closed", "上一轮已自然结束"),
            Link::Interrupted => ("interrupted", "发言者或可见消息顺序改变，断开上一轮对话"),
            Link::Expired => ("expired", "已超出本群的连续对话或补充时限"),
        };
        mark(out, state, why);
    }
    pub fn overlap(&self, body: &str) -> bool {
        !self.question.is_empty()
            && language::shares_topic(body, &format!("{} {}", self.question, self.answer))
    }
    pub fn relation(&self, cfg: &Value, body: &str) -> Relation {
        if self.task.is_some() {
            return Relation::Same;
        }
        if self.question.is_empty() || language::public(body) || language::greeting(body) {
            return Relation::New;
        }
        if language::social_question(body) {
            return Relation::New;
        }
        let relation = language::relation(
            body,
            self.question,
            self.answer,
            enabled(cfg, "topic_check", true),
        );
        if relation != Relation::Same
            && enabled(cfg, "session_enabled", true)
            && language::supplement(body)
        {
            return Relation::Same;
        }
        relation
    }
    pub fn social_turn(&self, cfg: &Value, body: &str) -> bool {
        matches!(self.link, Link::Answered | Link::PendingAssistant)
            && enabled(cfg, "session_enabled", true)
            && enabled(cfg, "cross_topic", true)
            && !language::public(body)
            && language::social_question(body)
    }
}
pub(super) fn mark(out: &mut Value, state: &str, reason: &str) {
    out["session_state"] = json!(state);
    out["session_reason"] = json!(reason);
}
