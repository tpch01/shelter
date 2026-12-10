use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Condvar, Mutex,
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Unlimited,
    Balanced,
    Quiet,
    Custom,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unlimited => "Sin límite",
            Self::Balanced => "Equilibrado",
            Self::Quiet => "Silencioso",
            Self::Custom => "Personalizado",
        }
    }

    pub fn rate(self, custom_kib: u32) -> u64 {
        match self {
            Self::Unlimited => 0,
            Self::Balanced => 25 * 1024 * 1024,
            Self::Quiet => 5 * 1024 * 1024,
            Self::Custom => u64::from(custom_kib.max(1)) * 1024,
        }
    }
}

struct Budget {
    rate: u64,
    direct: usize,
    external: usize,
    available: f64,
    updated: Instant,
}

impl Budget {
    fn share(&self) -> u64 {
        if self.rate == 0 {
            return 0;
        }
        let groups = self.external + usize::from(self.direct > 0);
        (self.rate / groups.max(1) as u64).max(1)
    }

    fn refill(&mut self, now: Instant) {
        self.available = (self.available
            + now.saturating_duration_since(self.updated).as_secs_f64() * self.share() as f64)
            .min(64.0 * 1024.0);
        self.updated = now;
    }
}

pub struct Meter {
    received: AtomicU64,
    budget: Mutex<Budget>,
    wake: Condvar,
}

pub struct Transfer<'a>(&'a Meter, bool);

impl Drop for Transfer<'_> {
    fn drop(&mut self) {
        let mut budget = self.0.budget.lock().unwrap();
        if self.1 {
            budget.external -= 1;
        } else {
            budget.direct -= 1;
        }
        self.0.wake.notify_all();
    }
}

impl Meter {
    pub fn new(rate: u64) -> Self {
        Self {
            received: AtomicU64::new(0),
            budget: Mutex::new(Budget {
                rate,
                direct: 0,
                external: 0,
                available: 0.0,
                updated: Instant::now(),
            }),
            wake: Condvar::new(),
        }
    }

    pub fn set_rate(&self, rate: u64) {
        let mut budget = self.budget.lock().unwrap();
        budget.rate = rate;
        budget.available = 0.0;
        budget.updated = Instant::now();
        self.wake.notify_all();
    }

    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    pub fn register(&self, external: bool) -> Transfer<'_> {
        let mut budget = self.budget.lock().unwrap();
        if external {
            budget.external += 1;
        } else {
            budget.direct += 1;
        }
        budget.available = 0.0;
        budget.updated = Instant::now();
        self.wake.notify_all();
        Transfer(self, external)
    }

    pub fn external_rate(&self) -> u64 {
        self.budget.lock().unwrap().share()
    }

    pub fn observe_download(&self, bytes: u64) {
        self.received.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn account<E>(&self, bytes: usize, check: impl Fn() -> Result<(), E>) -> Result<(), E> {
        self.received.fetch_add(bytes as u64, Ordering::Relaxed);
        let mut remaining = bytes as f64;
        let mut budget = self.budget.lock().unwrap();
        while remaining > 0.0 {
            check()?;
            let rate = budget.share();
            if rate == 0 {
                break;
            }
            budget.refill(Instant::now());
            let grant = remaining.min(budget.available);
            budget.available -= grant;
            remaining -= grant;
            if remaining > 0.0 {
                let wait =
                    Duration::from_secs_f64(remaining / rate as f64).min(Duration::from_millis(50));
                budget = self.wake.wait_timeout(budget, wait).unwrap().0;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capped_transfer_observes_the_shared_byte_budget() {
        let meter = Meter::new(256 * 1024);
        let elapsed = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| meter.account(32 * 1024, || Ok::<(), ()>(())).unwrap());
            }
        });
        assert_eq!(meter.received(), 64 * 1024);
        assert!(elapsed.elapsed() >= Duration::from_millis(240));
    }
}
