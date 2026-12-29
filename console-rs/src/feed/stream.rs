//! The Docker API multiplexes stdout and stderr, and a frame can split a JSON
//! record or a UTF-8 character. Never parse stderr or log the raw frames.
use super::{state, Duration, Instant, Utc, Value};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

const MAX: usize = 64 * 1024;

#[derive(Default)]
struct Decoder {
    packet: Vec<u8>,
    line: Vec<u8>,
}
impl Decoder {
    fn push(&mut self, bytes: &[u8], mut receive: impl FnMut(Value)) -> Result<(), ()> {
        if self.packet.len() + bytes.len() > MAX * 2 {
            return Err(());
        }
        self.packet.extend_from_slice(bytes);
        let mut data = self.packet.as_slice();
        while data.len() >= 8 {
            if !matches!(data[0], 1 | 2) || data[1..4] != [0, 0, 0] {
                return Err(());
            }
            let n = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
            if n > MAX {
                return Err(());
            }
            if data.len() < n + 8 {
                break;
            }
            if data[0] == 1 {
                for part in data[8..8 + n].split_inclusive(|b| *b == b'\n') {
                    if self.line.len() + part.len() > MAX {
                        return Err(());
                    }
                    self.line.extend_from_slice(part);
                    if part.ends_with(b"\n") {
                        receive(serde_json::from_slice(&self.line).map_err(|_| ())?);
                        self.line.clear();
                    }
                }
            }
            data = &data[8 + n..];
        }
        let consumed = self.packet.len() - data.len();
        self.packet.drain(..consumed);
        Ok(())
    }
}

async fn listen(titles: &[String]) -> Result<(), ()> {
    let mut response = timeout(
        Duration::from_secs(10),
        crate::native_admin::feed_stream(titles),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    let mut decoder = Decoder::default();
    while let Some(bytes) = timeout(Duration::from_secs(9), response.chunk())
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?
    {
        decoder.push(&bytes, |value| {
            state().input(&value, Utc::now().timestamp(), Instant::now())
        })?;
    }
    Ok(())
}

pub(super) async fn run(mut rx: watch::Receiver<Vec<String>>) {
    let mut delay = 1;
    loop {
        let titles = rx.borrow_and_update().clone();
        if titles.is_empty() {
            if rx.changed().await.is_err() {
                return;
            }
            continue;
        }
        loop {
            let started = Instant::now();
            let changed = tokio::select! {
                _ = rx.changed() => true,
                _ = listen(&titles) => false,
            };
            state().heartbeat = None;
            if changed {
                if rx.has_changed().is_err() {
                    return;
                }
                break;
            }
            if started.elapsed().as_secs() > 150 {
                // The bounded helper exited as scheduled.
                delay = 1;
                continue;
            }
            tokio::select! {
                result = rx.changed() => {if result.is_err() { return; } break;},
                _ = sleep(Duration::from_secs(delay)) => {}
            }
            delay = (delay * 2).min(30);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_wire_handles_fragmented_unicode_ignores_stderr_and_has_a_cap() {
        let mut decoder = Decoder::default();
        let mut events = Vec::new();
        let payload = "{\"chat\":\"一群\"}\n{}\n".as_bytes();
        for (stream, part) in [(1, &payload[..10]), (2, &b"bad\n"[..]), (1, &payload[10..])] {
            let wire = [
                &[stream, 0, 0, 0][..],
                &(part.len() as u32).to_be_bytes(),
                part,
            ]
            .concat();
            for chunk in wire.chunks(3) {
                decoder.push(chunk, |v| events.push(v)).unwrap();
            }
        }
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["chat"], "一群");
        assert!(decoder
            .push(&[1, 0, 0, 0, 255, 255, 255, 255], |_| {})
            .is_err());
    }
}
