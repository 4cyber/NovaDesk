//! "Richiesta di accesso": a viewer without a password asks to come in and
//! waits until someone at the host clicks Accetta (with "Chiedi conferma per
//! ogni connessione", viewers with a password too). For a request both sides
//! show the same verification code (secure.rs).
//!
//! The app shows the request (`set_notifier`) and answers it (`answer`).
//! Without a notifier (`--server`) there is nobody to ask: refused.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::oneshot;

/// Nobody answering within this long means no.
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize, Clone, Debug)]
pub struct AccessRequest {
    pub id: u64,
    /// Address, or "Internet · <id>".
    pub peer: String,
    /// Unix time (seconds) when it arrived.
    pub time: u64,
    /// Seconds the host has to answer.
    pub timeout: u64,
    /// Verification code of a request without password (`None`: the viewer has the password).
    pub code: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Decision {
    Accepted,
    Rejected,
    /// Nobody answered in time.
    TimedOut,
    /// Another request is already waiting.
    Busy,
}

type Notifier = Box<dyn Fn(&AccessRequest) + Send + Sync>;

#[derive(Default)]
pub struct Approvals {
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, (AccessRequest, oneshot::Sender<bool>)>>,
    notifier: Mutex<Option<Notifier>>,
}

impl Approvals {
    /// Called for each new request: shows it to whoever sits at the host.
    pub fn set_notifier(&self, notify: impl Fn(&AccessRequest) + Send + Sync + 'static) {
        *self.notifier.lock().unwrap() = Some(Box::new(notify));
    }

    /// True if requests can be shown to someone (the app is running with its window).
    pub fn has_notifier(&self) -> bool {
        self.notifier.lock().unwrap().is_some()
    }

    /// Asks whoever sits at the host; waits at most `timeout`.
    pub async fn ask(&self, peer: &str, code: Option<String>, timeout: Duration) -> Decision {
        let (tx, rx) = oneshot::channel();
        let request = {
            let mut pending = self.pending.lock().unwrap();
            // One at a time: whoever has the password cannot flood the screen
            if !pending.is_empty() {
                return Decision::Busy;
            }
            let request = AccessRequest {
                id: self.next_id.fetch_add(1, Ordering::Relaxed) + 1,
                peer: peer.to_string(),
                time: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
                timeout: timeout.as_secs(),
                code,
            };
            pending.insert(request.id, (request.clone(), tx));
            request
        };
        // Removes the request however this ends, also if the caller gives up waiting
        let _cleanup = Cleanup { approvals: self, id: request.id };
        match self.notifier.lock().unwrap().as_ref() {
            Some(notify) => notify(&request),
            None => return Decision::Rejected,
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(true)) => Decision::Accepted,
            Ok(_) => Decision::Rejected,
            Err(_) => Decision::TimedOut,
        }
    }

    /// The answer from the app; false if the request is gone (timed out, viewer left).
    pub fn answer(&self, id: u64, accept: bool) -> bool {
        match self.pending.lock().unwrap().remove(&id) {
            Some((_, tx)) => tx.send(accept).is_ok(),
            None => false,
        }
    }

    /// Requests waiting now (the app asks on start, in case it missed the event).
    pub fn pending(&self) -> Vec<AccessRequest> {
        self.pending.lock().unwrap().values().map(|(r, _)| r.clone()).collect()
    }
}

struct Cleanup<'a> {
    approvals: &'a Approvals,
    id: u64,
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        self.approvals.pending.lock().unwrap().remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn requests_are_answered_timed_out_or_busy() {
        let approvals = Arc::new(Approvals::default());
        // No one to ask: refused
        assert_eq!(approvals.ask("10.0.0.2", None, Duration::from_secs(1)).await, Decision::Rejected);

        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        approvals.set_notifier(move |r| s.lock().unwrap().push(r.id));

        let a = approvals.clone();
        let waiting = tokio::spawn(async move { a.ask("10.0.0.2", None, Duration::from_secs(5)).await });
        while approvals.pending().is_empty() {
            tokio::task::yield_now().await;
        }
        // A second viewer while the first one waits
        assert_eq!(approvals.ask("10.0.0.3", None, Duration::from_secs(5)).await, Decision::Busy);
        let id = approvals.pending()[0].id;
        assert_eq!(seen.lock().unwrap().as_slice(), &[id]);
        assert!(approvals.answer(id, true));
        assert_eq!(waiting.await.unwrap(), Decision::Accepted);
        assert!(!approvals.answer(id, true));

        let a = approvals.clone();
        let waiting = tokio::spawn(async move { a.ask("10.0.0.2", None, Duration::from_secs(5)).await });
        while approvals.pending().is_empty() {
            tokio::task::yield_now().await;
        }
        approvals.answer(approvals.pending()[0].id, false);
        assert_eq!(waiting.await.unwrap(), Decision::Rejected);

        assert_eq!(approvals.ask("10.0.0.2", Some("1234".into()), Duration::from_millis(50)).await, Decision::TimedOut);
        assert!(approvals.pending().is_empty());

        // The viewer leaves while waiting: the request goes away
        let a = approvals.clone();
        let waiting = tokio::spawn(async move { a.ask("10.0.0.2", None, Duration::from_secs(5)).await });
        while approvals.pending().is_empty() {
            tokio::task::yield_now().await;
        }
        waiting.abort();
        let _ = waiting.await;
        assert!(approvals.pending().is_empty());
    }
}
