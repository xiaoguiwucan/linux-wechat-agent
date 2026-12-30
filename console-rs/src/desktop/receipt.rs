//! Pending readbacks never outlive this desktop client or become an outbox.
//! Only an opaque token leaves the desktop layer. The saved draft, quote
//! and original window stay in memory and are never carried across restarts.
use super::{transient_echo_read, Desktop, Echo, Frame, Quote};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::time::{sleep_until, timeout_at, Instant};

const LIFETIME: Duration = Duration::from_secs(45);
const CAPACITY: usize = 32;

struct Probe {
    token: u64,
    expires: Instant,
    before: Arc<Frame>,
    body: String,
    quote: Option<Quote>,
}

type Rooms = HashMap<String, Arc<Probe>>;

#[derive(Default)]
pub(super) struct Probes(Arc<Mutex<Rooms>>);

impl Probes {
    fn rooms(&self) -> MutexGuard<'_, Rooms> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn invalidate(&self, chat: &str) {
        self.rooms().remove(chat);
    }

    pub(super) fn keep(
        &self,
        chat: &str,
        before: impl Into<Arc<Frame>>,
        body: &str,
        quote: Option<&Quote>,
    ) -> u64 {
        let now = Instant::now();
        let expires = now + LIFETIME;
        let token = uuid::Uuid::new_v4().as_u64_pair().1;
        let mut rooms = self.rooms();
        rooms.retain(|k, p| k != chat && p.expires > now);
        if rooms.len() >= CAPACITY {
            if let Some((oldest, _)) = rooms.iter().min_by_key(|(_, p)| p.expires) {
                let oldest = oldest.clone();
                rooms.remove(&oldest);
            }
        }
        rooms.insert(
            chat.to_owned(),
            Arc::new(Probe {
                token,
                expires,
                before: before.into(),
                body: body.to_owned(),
                quote: quote.cloned(),
            }),
        );
        drop(rooms);
        // Even when a caller gives up, release the transcript at its deadline.
        // The timer holds neither the frame nor a strong client reference.
        let weak = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            sleep_until(expires).await;
            if let Some(map) = weak.upgrade() {
                map.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|_, p| p.expires > Instant::now());
            }
        });
        token
    }

    fn find(&self, chat: &str, token: u64) -> Option<Arc<Probe>> {
        self.rooms()
            .get(chat)
            .filter(|p| p.token == token && p.expires > Instant::now())
            .cloned()
    }

    fn resolve(&self, chat: &str, probe: &Arc<Probe>, result: Echo) -> Option<bool> {
        let mut rooms = self.rooms();
        // Concurrent checks, timeouts and subsequent submissions must not
        // turn one acknowledgment into two successful receipt transactions.
        if !rooms.get(chat).is_some_and(|p| Arc::ptr_eq(p, probe)) {
            return Some(false);
        }
        if probe.expires <= Instant::now() {
            rooms.remove(chat);
            return Some(false);
        }
        if matches!(result, Echo::Pending) {
            return None;
        }
        rooms.remove(chat);
        Some(matches!(result, Echo::Confirmed { .. }))
    }
}

impl Desktop {
    /// One GET-only probe of the original focused window. None permits a
    /// later read. Both true and false consume the token permanently.
    pub(crate) async fn recheck_echo(
        &self,
        chat: &str,
        token: u64,
    ) -> Result<Option<bool>, String> {
        let client = self.endpoint()?;
        let Some(probe) = client.probes.find(chat, token) else {
            return Ok(Some(false));
        };
        let Ok(_lease) = self.lock.try_read() else {
            return Ok(None);
        };
        let until = probe.expires.min(Instant::now() + Duration::from_secs(2));
        let read = client.frame(Some(&probe.before.window));
        let evidence = match timeout_at(until, read).await {
            Ok(Ok(frame)) => frame.text_echo(&probe.before, &probe.body, probe.quote.as_ref()),
            Ok(Err(reason)) if transient_echo_read(&reason) => Echo::Pending,
            Err(_) => Echo::Pending,
            Ok(Err(_)) => Echo::Conflict,
        };
        Ok(client.probes.resolve(chat, &probe, evidence))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::tests::{payload, read};

    #[tokio::test]
    async fn bounded_probe_table_rejects_expired_and_superseded_tokens() {
        let probes = Probes::default();
        let group = "演练甲群";
        let keep = |chat: &str| probes.keep(chat, read(&payload()), "已提交", None);
        let original = keep(group);
        let token = keep(group);
        assert_eq!(probes.rooms().len(), 1);
        assert!(probes.find(group, original).is_none());
        // Simulate expiry while a GET is in flight, without a real 45s wait.
        {
            let mut rooms = probes.rooms();
            let current = Arc::get_mut(rooms.get_mut(group).unwrap()).unwrap();
            let now = Instant::now();
            assert!(current.expires <= now + Duration::from_secs(45));
            current.expires = now;
        }
        assert!(probes.find(group, token).is_none());
        let expired = probes.rooms().get(group).unwrap().clone();
        assert_eq!(
            probes.resolve(group, &expired, Echo::Confirmed { trailing: 0 }),
            Some(false)
        );
        for n in 0..40 {
            keep(&format!("演练群{n}"));
            assert!(probes.rooms().len() <= 32);
        }
        assert_eq!(probes.rooms().len(), 32);
    }
}
