use anyhow::{Result, bail};
use reqwest::{Response, StatusCode, header::RETRY_AFTER};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tokio::{sync::Notify, time::Instant};
use url::Url;

const GLOBAL: usize = 32;
const BULK: usize = 24;
const ORIGIN: usize = 10;
const ORIGIN_BULK: usize = 8;
pub(crate) const ULTRA_RANGE_LIMIT: usize = 64;

#[derive(Clone, Copy)]
pub(crate) enum Traffic {
    Interactive,
    Bulk,
    UltraRange,
}

impl Traffic {
    fn has_space(self, active: usize, bulk: usize, limit: usize, bulk_limit: usize) -> bool {
        let interactive_reserve = limit - bulk_limit;
        let expanded_limit = ULTRA_RANGE_LIMIT + interactive_reserve;
        match self {
            Self::Interactive => {
                active < limit || (active < expanded_limit && active - bulk < interactive_reserve)
            }
            Self::Bulk => active < limit && bulk < bulk_limit,
            Self::UltraRange => active < expanded_limit && bulk < ULTRA_RANGE_LIMIT,
        }
    }
}

#[derive(Default)]
struct Origin {
    active: usize,
    bulk: usize,
    cooldown: Option<Instant>,
}

#[derive(Default)]
struct State {
    active: usize,
    bulk: usize,
    origins: HashMap<String, Origin>,
}

#[derive(Default)]
pub(crate) struct Admission {
    state: Mutex<State>,
    ready: Notify,
}

pub(crate) struct Permit {
    limits: Arc<Admission>,
    origin: String,
    bulk: bool,
}

impl Admission {
    pub(crate) async fn acquire(self: &Arc<Self>, url: &Url, traffic: Traffic) -> Result<Permit> {
        let key = url.origin().ascii_serialization();
        loop {
            let notified = self.ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let (permit, wait_until) = self.acquire_now(&key, traffic);
            if let Some(permit) = permit {
                return Ok(permit);
            };
            if let Some(until) = wait_until {
                if until.saturating_duration_since(Instant::now()) > Duration::from_secs(30) {
                    bail!("the origin asked UFD to wait before making more requests");
                }
                tokio::select! {
                    _ = tokio::time::sleep_until(until) => {},
                    _ = notified => {},
                }
            } else {
                notified.await;
            }
        }
    }

    pub(crate) fn try_acquire(self: &Arc<Self>, url: &Url, traffic: Traffic) -> Option<Permit> {
        self.acquire_now(&url.origin().ascii_serialization(), traffic)
            .0
    }

    fn acquire_now(
        self: &Arc<Self>,
        key: &str,
        traffic: Traffic,
    ) -> (Option<Permit>, Option<Instant>) {
        let mut state = self.state.lock().unwrap();
        let global = traffic.has_space(state.active, state.bulk, GLOBAL, BULK);
        let origin = state.origins.entry(key.to_owned()).or_default();
        let now = Instant::now();
        let cooldown = origin.cooldown.filter(|until| *until > now);
        if global
            && cooldown.is_none()
            && traffic.has_space(origin.active, origin.bulk, ORIGIN, ORIGIN_BULK)
        {
            let bulk = !matches!(traffic, Traffic::Interactive);
            origin.active += 1;
            origin.bulk += usize::from(bulk);
            state.active += 1;
            state.bulk += usize::from(bulk);
            return (
                Some(Permit {
                    limits: self.clone(),
                    origin: key.to_owned(),
                    bulk,
                }),
                None,
            );
        }
        if origin.active == 0 && cooldown.is_none() {
            state.origins.remove(key);
        }
        (None, cooldown)
    }
}

impl Permit {
    pub(crate) fn observe(&self, response: &Response) -> Option<Duration> {
        let explicit = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok());
        if response.status() != StatusCode::TOO_MANY_REQUESTS
            && (explicit.is_none()
                || !matches!(response.status().as_u16(), 408 | 500 | 502 | 503 | 504))
        {
            return None;
        }
        let delay = explicit
            .and_then(|value| {
                value.parse().ok().map(Duration::from_secs).or_else(|| {
                    httpdate::parse_http_date(value)
                        .ok()
                        .map(|date| date.duration_since(SystemTime::now()).unwrap_or_default())
                })
            })
            .unwrap_or(Duration::from_secs(4))
            .clamp(Duration::from_secs(1), Duration::from_secs(24 * 3600));
        let mut state = self.limits.state.lock().unwrap();
        let origin = state.origins.get_mut(&self.origin).unwrap();
        let until = Instant::now() + delay;
        origin.cooldown = Some(origin.cooldown.map_or(until, |current| current.max(until)));
        Some(delay)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self.limits.state.lock().unwrap();
        state.active -= 1;
        state.bulk -= usize::from(self.bulk);
        let origin = state.origins.get_mut(&self.origin).unwrap();
        origin.active -= 1;
        origin.bulk -= usize::from(self.bulk);
        if origin.active == 0 && origin.cooldown.is_none_or(|until| until <= Instant::now()) {
            state.origins.remove(&self.origin);
        }
        if state.origins.len() > 256 {
            let now = Instant::now();
            state.origins.retain(|_, origin| {
                origin.active != 0 || origin.cooldown.is_some_and(|until| until > now)
            });
            if state.origins.len() > 1024
                && let Some(key) = state
                    .origins
                    .iter()
                    .filter(|(_, origin)| origin.active == 0)
                    .min_by_key(|(_, origin)| origin.cooldown)
                    .map(|(key, _)| key.clone())
            {
                state.origins.remove(&key);
            }
        }
        drop(state);
        self.limits.ready.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn interactive_requests_have_capacity_during_bulk_downloads() -> Result<()> {
        let limits = Arc::new(Admission::default());
        let url = Url::parse("https://example.com/file")?;
        let mut bulk = Vec::new();
        for _ in 0..ORIGIN_BULK {
            bulk.push(limits.acquire(&url, Traffic::Bulk).await?);
        }
        assert!(limits.try_acquire(&url, Traffic::Bulk).is_none());
        let wait = Duration::from_millis(50);
        assert!(
            tokio::time::timeout(wait, limits.acquire(&url, Traffic::Bulk))
                .await
                .is_err()
        );
        let _page =
            tokio::time::timeout(wait, limits.acquire(&url, Traffic::Interactive)).await??;
        bulk.pop();
        let _request = tokio::time::timeout(wait, limits.acquire(&url, Traffic::Bulk)).await??;
        Ok(())
    }

    #[tokio::test]
    async fn ultra_ranges_share_limits_and_leave_space_for_web_requests() -> Result<()> {
        let limits = Arc::new(Admission::default());
        let origin = Url::parse("https://example.com/file")?;
        let other = Url::parse("https://example.net/file")?;
        let wait = Duration::from_millis(50);
        let mut ranges = Vec::new();
        for _ in 0..ULTRA_RANGE_LIMIT {
            ranges.push(
                tokio::time::timeout(wait, limits.acquire(&origin, Traffic::UltraRange)).await??,
            );
        }
        assert!(
            tokio::time::timeout(wait, limits.acquire(&other, Traffic::UltraRange))
                .await
                .is_err()
        );
        let _page =
            tokio::time::timeout(wait, limits.acquire(&origin, Traffic::Interactive)).await??;
        let _other_page =
            tokio::time::timeout(wait, limits.acquire(&other, Traffic::Interactive)).await??;
        ranges.pop();
        let _range =
            tokio::time::timeout(wait, limits.acquire(&other, Traffic::UltraRange)).await??;
        Ok(())
    }
}
