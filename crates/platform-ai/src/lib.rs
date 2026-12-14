use anyhow::{ensure, Result};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::Url;

// Shared by all AI domains within one API process. No unbounded waiting queue.
pub struct Gateway {
    pub endpoint: Url,
    global: Arc<Semaphore>,
    per_account: usize,
    accounts: Mutex<HashMap<i64, Weak<Semaphore>>>,
}

pub struct Permit {
    _account: OwnedSemaphorePermit,
    _global: OwnedSemaphorePermit,
}

impl Gateway {
    pub fn new(endpoint: &str, global: usize, per_account: usize) -> Result<Self> {
        let endpoint = Url::parse(endpoint)?;
        ensure!(
            endpoint.scheme() == "https"
                && endpoint.has_host()
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.query().is_none()
                && endpoint.fragment().is_none(),
            "Expected HTTPS AI base URL without credentials, query or fragment"
        );
        ensure!(
            (1..=256).contains(&global) && (1..=global).contains(&per_account),
            "Invalid AI concurrency limits"
        );
        Ok(Self {
            endpoint,
            global: Arc::new(Semaphore::new(global)),
            per_account,
            accounts: Mutex::default(),
        })
    }

    pub fn try_acquire(&self, user_id: i64) -> Option<Permit> {
        let global = self.global.clone().try_acquire_owned().ok()?;
        let mut accounts = self.accounts.lock().ok()?;
        accounts.retain(|_, limit| limit.strong_count() > 0);
        let account = accounts
            .get(&user_id)
            .and_then(Weak::upgrade)
            .unwrap_or_else(|| {
                let limit = Arc::new(Semaphore::new(self.per_account));
                accounts.insert(user_id, Arc::downgrade(&limit));
                limit
            });
        Some(Permit {
            _account: account.try_acquire_owned().ok()?,
            _global: global,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_both_limits_and_releases_on_drop() {
        let gateway = Gateway::new("https://gateway.example/v1", 2, 1).unwrap();
        let first = gateway.try_acquire(10).unwrap();
        assert!(gateway.try_acquire(10).is_none());
        let _second = gateway.try_acquire(20).unwrap();
        assert!(gateway.try_acquire(30).is_none());
        drop(first);
        assert!(gateway.try_acquire(10).is_some());
    }

    #[test]
    fn refuses_invalid_config() {
        assert!(Gateway::new("https://gateway.example", 1, 2).is_err());
        assert!(Gateway::new("https://gateway.example?key=x", 2, 1).is_err());
        assert!(Gateway::new("http://gateway.example", 2, 1).is_err());
    }
}
