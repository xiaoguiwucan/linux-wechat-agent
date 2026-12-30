//! Independent GETs while the writer owns the keyboard. Never request a
//! focus change, open a menu, accept a draft, or dispatch from this sample.
use super::*;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};

// Lives for a single send + GET-only sampler pair. Only negative evidence
// may flow back from the sampler, never permission to submit or confirm.
#[derive(Default)]
pub(crate) struct EchoWatch {
    before: OnceLock<Arc<Frame>>,
    contested: AtomicBool,
}

impl EchoWatch {
    pub(super) fn arm(&self, before: Arc<Frame>) {
        if self.before.set(before).is_err() {
            self.contested.store(true, Ordering::Release);
        }
    }

    pub(super) fn observe(&self, frame: &Frame, body: &str) {
        if self
            .before
            .get()
            .is_some_and(|before| frame.foreign_echo(before, body))
        {
            self.contested.store(true, Ordering::Release);
        }
    }

    pub(super) fn contested(&self) -> bool {
        self.contested.load(Ordering::Acquire)
    }
}

impl Desktop {
    pub(crate) async fn receive_only(
        &self,
        names: &[String],
        watch: &EchoWatch,
        body: &str,
    ) -> Result<Vec<Value>, String> {
        let ep = self.endpoint()?;
        let d = ep.request("/desktop", None).await?;
        let w = Window::parse(&d)?;
        let main = Frame::parse(
            w.clone(),
            &ep.request(&format!("/window/{}/tree", w.id), None).await?,
        )?;
        let mut out = Vec::new();
        for name in names {
            let Ok(session) = main.session(name) else {
                continue;
            };
            let Ok(room) = w.room(&d, name) else { continue };
            let v = if let Some(room) = room {
                let Ok(raw) = ep.request(&format!("/window/{}/tree", room.id), None).await else {
                    continue;
                };
                let Ok(f) = Frame::project(room, &raw, Some(session)) else {
                    continue;
                };
                watch.observe(&f, body);
                f.summary()
            } else if main.summary()["active"] == *name {
                watch.observe(&main, body);
                main.summary()
            } else {
                continue;
            };
            if v["verified"] == true
                && v["active"] == *name
                && v["group"] == true
                && v["popup"] == false
                && v["draft"] == false
                && v["searching"] == false
                && v["panel_open"] == false
            {
                out.push(v);
            }
        }
        Ok(out)
    }
}
