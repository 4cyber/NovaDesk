//! Viewer input played back with the timing it was made with.
//!
//! A viewer sends pointer moves as the pointer moves, but they do not arrive that way:
//! a busy webview (decrypting and drawing frames) sends several at once, Wi-Fi hands
//! packets over in bunches, a relay adds its own jitter. Applied as they arrive, the
//! pointer here jumps and then stands still, and whatever follows it (a window being
//! dragged, a scrolled page) moves in jerks even when the stream itself is smooth.
//!
//! Viewers that know it stamp each move with the time of its pointer event (`t`, in
//! milliseconds of the viewer's own clock). Moves are then applied at that time plus
//! the link's least delay plus a small allowance for its jitter, so they keep the
//! spacing they had over there. The allowance follows the jitter actually seen and
//! never goes beyond `MAX_DELAY_MS`: on a steady link it is a millisecond or two.
//! Moves without a time (older viewers) keep their place in the queue. Everything else
//! (buttons, keys, the wheel) is not held back: it makes the moves still waiting due at
//! once, so the newest of them is applied first and a click lands where the pointer
//! was when it happened, without the allowance added to the moves.
//!
//! The input runs on its own thread: injecting it can block (a D-Bus call to the
//! compositor, the system service's pipe), and the session's receive loop must not
//! wait on it with acknowledges queued behind.

use std::collections::VecDeque;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Longest wait added to a move to even out the jitter of the link.
const MAX_DELAY_MS: f64 = 40.0;
/// The least delay is the lowest of the current and of the previous period this long:
/// it follows the link (and the drift between the two clocks) when that changes.
const BASE_PERIOD: Duration = Duration::from_secs(2);
/// How fast the allowance comes down once moves arrive on time again (time constant).
const JITTER_DECAY_MS: f64 = 180.0;
/// A move that comes this much later than the least delay starts the allowance over:
/// the viewer stopped (a pause, its app in the background), it is not jitter.
const GAP_MS: f64 = 250.0;

/// When each move should be applied.
pub struct Playout {
    epoch: Instant,
    /// Lowest (arrival - `t`) of the current and of the previous period.
    base: (f64, f64),
    base_since: Instant,
    /// How late moves come beyond the least delay: the latest one at once, then down
    /// with the time that passes (`JITTER_DECAY_MS`), so that the next bunch keeps its
    /// spacing too but one late move does not slow down the seconds after it.
    jitter: f64,
    /// When `jitter` was last updated (ms since `epoch`).
    jitter_at: f64,
    /// The time given to the move before: moves never overtake each other.
    last: f64,
}

impl Playout {
    pub fn new(now: Instant) -> Self {
        Self { epoch: now, base: (f64::INFINITY, f64::INFINITY), base_since: now, jitter: 0.0, jitter_at: 0.0, last: 0.0 }
    }

    fn ms(&self, at: Instant) -> f64 {
        at.saturating_duration_since(self.epoch).as_secs_f64() * 1000.0
    }

    /// When to apply a move made at `t` (viewer's clock, ms) that arrived `now`.
    pub fn schedule(&mut self, t: f64, now: Instant) -> Instant {
        let now_ms = self.ms(now);
        let offset = now_ms - t;
        if now.duration_since(self.base_since) >= BASE_PERIOD {
            self.base = (f64::INFINITY, self.base.0);
            self.base_since = now;
        }
        self.base.0 = self.base.0.min(offset);
        let base = self.base.0.min(self.base.1);
        let late = offset - base;
        if late > GAP_MS {
            self.jitter = 0.0;
        } else if late > self.jitter {
            self.jitter = late;
        } else {
            let fade = (-(now_ms - self.jitter_at).max(0.0) / JITTER_DECAY_MS).exp();
            self.jitter = late + (self.jitter - late) * fade;
        }
        self.jitter_at = now_ms;
        let target = (t + base + self.jitter.min(MAX_DELAY_MS))
            .max(self.last)
            // Never later than the allowance from now (a clock that jumped, a stale base)
            .min(now_ms + MAX_DELAY_MS);
        self.last = target;
        self.epoch + Duration::from_secs_f64(target.max(0.0) / 1000.0)
    }

    /// A job applied now, with the moves queued before it: the moves after it are not
    /// held behind the times those moves had.
    pub fn now(&mut self, now: Instant) -> Instant {
        self.last = self.ms(now);
        now
    }

    /// A job without a time of its own goes after everything queued before it.
    pub fn after_queued(&mut self, now: Instant) -> Instant {
        let target = self.ms(now).max(self.last);
        self.last = target;
        self.epoch + Duration::from_secs_f64(target / 1000.0)
    }
}

/// One piece of input for the player.
pub enum Job<T> {
    /// A pointer move: only the newest of several due at once is applied.
    Move { job: T, t: Option<f64> },
    /// Anything else (buttons, keys, wheel): applied in order, at once, after the
    /// newest of the moves still waiting.
    Other(T),
}

/// The player's thread: applies jobs with `apply` at their time, in order.
pub struct Player<T: Send + 'static> {
    jobs: Option<mpsc::Sender<Job<T>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl<T: Send + 'static> Player<T> {
    pub fn start(apply: impl FnMut(T) + Send + 'static) -> Self {
        let (jobs, queue) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("novadesk-input".into())
            .spawn(move || run(queue, apply))
            .ok();
        Self { jobs: Some(jobs), thread }
    }

    pub fn send(&self, job: Job<T>) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(job);
        }
    }

    /// Applies what is still queued (at once) and waits for the thread, at most `limit`.
    pub fn finish(mut self, limit: Duration) {
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take() {
            let deadline = Instant::now() + limit;
            while !thread.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn run<T>(queue: mpsc::Receiver<Job<T>>, mut apply: impl FnMut(T)) {
    let mut playout = Playout::new(Instant::now());
    // Jobs waiting for their time, in order: (when, is a move, job)
    let mut waiting: VecDeque<(Instant, bool, T)> = VecDeque::new();
    let mut open = true;
    while open || !waiting.is_empty() {
        let next = match waiting.front() {
            None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(_) if !open => Err(RecvTimeoutError::Timeout),
            Some((at, _, _)) => queue.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        match next {
            Ok(job) => {
                let now = Instant::now();
                let (at, is_move, job) = match job {
                    Job::Move { job, t: Some(t) } => (playout.schedule(t, now), true, job),
                    Job::Move { job, t: None } => (playout.after_queued(now), true, job),
                    Job::Other(job) => {
                        // What is waiting is due now: same order, moves collapsed
                        for entry in waiting.iter_mut() {
                            entry.0 = entry.0.min(now);
                        }
                        (playout.now(now), false, job)
                    }
                };
                waiting.push_back((at, is_move, job));
            }
            Err(RecvTimeoutError::Disconnected) => open = false,
            Err(RecvTimeoutError::Timeout) => {}
        }
        // Everything due (all of it once the session is over), moves collapsed into the
        // newest one before the next other job
        let now = Instant::now();
        while let Some((at, is_move, _)) = waiting.front() {
            if open && *at > now {
                break;
            }
            let is_move = *is_move;
            let (_, _, job) = waiting.pop_front().unwrap();
            let superseded = is_move
                && waiting.front().is_some_and(|(next_at, next_move, _)| *next_move && (!open || *next_at <= now));
            if !superseded {
                apply(job);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(d: Duration) -> f64 {
        d.as_secs_f64() * 1000.0
    }

    #[test]
    fn bunched_moves_get_their_spacing_back() {
        let start = Instant::now();
        let mut p = Playout::new(start);
        // Steady moves every 8 ms, 5 ms of delay: applied at once
        let mut at = 0.0;
        for i in 0..50 {
            let t = 1000.0 + i as f64 * 8.0;
            at = 5.0 + i as f64 * 8.0;
            let when = p.schedule(t, start + Duration::from_secs_f64(at / 1000.0));
            assert!(ms(when.duration_since(start)) - at < 2.0, "steady link, no wait");
        }
        // Then the viewer stalls and four moves made 8 ms apart arrive together
        let arrival = at + 40.0;
        let now = start + Duration::from_secs_f64(arrival / 1000.0);
        let times: Vec<f64> = (1..=4)
            .map(|k| ms(p.schedule(1000.0 + (49 + k) as f64 * 8.0 + 0.0, now).duration_since(start)))
            .collect();
        for pair in times.windows(2) {
            assert!((pair[1] - pair[0] - 8.0).abs() < 0.5, "spaced as made: {:?}", times);
        }
        assert!(times[3] - arrival <= MAX_DELAY_MS + 0.01, "never held too long: {:?}", times);
    }

    #[test]
    fn moves_never_overtake_and_jobs_keep_their_place() {
        let start = Instant::now();
        let mut p = Playout::new(start);
        let a = p.schedule(100.0, start);
        let b = p.schedule(90.0, start + Duration::from_millis(1));
        assert!(b >= a);
        let c = p.after_queued(start + Duration::from_millis(1));
        assert!(c >= b);
    }

    #[test]
    fn one_late_move_does_not_slow_the_next_second() {
        let start = Instant::now();
        let mut p = Playout::new(start);
        let at = |ms: f64| start + Duration::from_secs_f64(ms / 1000.0);
        // Steady moves every 8 ms, then one 40 ms late
        for i in 0..20 {
            p.schedule(i as f64 * 8.0, at(5.0 + i as f64 * 8.0));
        }
        p.schedule(20.0 * 8.0, at(5.0 + 20.0 * 8.0 + 40.0));
        // Half a second of moves on time later: the allowance is back to a few ms
        let mut wait = 0.0;
        for i in 21..90 {
            let arrival = 5.0 + i as f64 * 8.0 + 40.0;
            wait = ms(p.schedule(i as f64 * 8.0 + 40.0, at(arrival)).duration_since(start)) - arrival;
        }
        assert!(wait < 3.0, "allowance still {wait} ms");
    }

    #[test]
    fn clicks_are_not_held_behind_timed_moves() {
        let (tx, rx) = mpsc::channel();
        let player = Player::start(move |v: u32| {
            let _ = tx.send((v, Instant::now()));
        });
        // A move 50 ms late raises the allowance: the next one, on time, waits for it
        player.send(Job::Move { job: 1, t: Some(0.0) });
        std::thread::sleep(Duration::from_millis(150));
        player.send(Job::Move { job: 2, t: Some(100.0) });
        std::thread::sleep(Duration::from_millis(50));
        let sent = Instant::now();
        player.send(Job::Move { job: 3, t: Some(200.0) });
        // The click right after it: the move is applied at once, then the click
        player.send(Job::Other(100));
        std::thread::sleep(Duration::from_millis(20));
        let got: Vec<(u32, Instant)> = rx.try_iter().collect();
        player.finish(Duration::from_secs(1));
        let order: Vec<u32> = got.iter().map(|g| g.0).collect();
        assert_eq!(order, vec![1, 2, 3, 100], "the waiting move, then the click");
        let click = got.last().unwrap().1.duration_since(sent);
        assert!(click < Duration::from_millis(15), "click held {click:?}");
    }

    #[test]
    fn player_applies_in_order_and_collapses_due_moves() {
        let (tx, rx) = mpsc::channel();
        let player = Player::start(move |v: u32| {
            let _ = tx.send(v);
        });
        // Moves without times: due at once, only the newest before the click counts
        for v in 0..5 {
            player.send(Job::Move { job: v, t: None });
        }
        player.send(Job::Other(100));
        player.send(Job::Move { job: 7, t: None });
        player.finish(Duration::from_secs(1));
        let got: Vec<u32> = rx.try_iter().collect();
        assert_eq!(got.last(), Some(&7));
        let click = got.iter().position(|&v| v == 100).unwrap();
        assert_eq!(got[click - 1], 4, "the click comes after the last move before it: {:?}", got);
    }
}
