//! Waiting for the next frame.
//!
//! macOS stretches ordinary timed waits when it sees fit (a server started
//! by launchd or from a background app is a typical case): a 40 ms wait
//! then takes around 180 ms, and a string set to 25 frames a second gets
//! five. Timers marked critical are left alone, so on macOS the short
//! waits between frames use one of those.

#[cfg(any(target_os = "macos", test))]
use std::time::Duration;
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::Instant,
};

/// Waits shorter than this are between frames and have to be on time;
/// longer ones are an idle thread checking in, where late does no harm.
#[cfg(target_os = "macos")]
const PRECISE_BELOW: Duration = Duration::from_millis(150);
/// How long a command can wait to be noticed between frames.
#[cfg(target_os = "macos")]
const SLICE: Duration = Duration::from_millis(4);

pub struct Pacer {
    #[cfg(target_os = "macos")]
    queue: Option<std::os::fd::OwnedFd>,
}

impl Pacer {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            queue: {
                use std::os::fd::FromRawFd;
                // SAFETY: `kqueue` takes no arguments; a descriptor it
                // returns is ours alone to own.
                let fd = unsafe { libc::kqueue() };
                (fd >= 0).then(|| unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
            },
        }
    }

    /// The next message, or `Timeout` once `deadline` has come.
    pub fn recv<T>(&self, rx: &Receiver<T>, deadline: Instant) -> Result<T, RecvTimeoutError> {
        #[cfg(target_os = "macos")]
        if let Some(queue) = &self.queue {
            use std::sync::mpsc::TryRecvError;
            loop {
                match rx.try_recv() {
                    Ok(message) => return Ok(message),
                    Err(TryRecvError::Disconnected) => return Err(RecvTimeoutError::Disconnected),
                    Err(TryRecvError::Empty) => {}
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(RecvTimeoutError::Timeout);
                }
                if left >= PRECISE_BELOW {
                    return rx.recv_timeout(left);
                }
                if !sleep_on_time(queue, left.min(SLICE)) {
                    return rx.recv_timeout(left);
                }
            }
        }
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    }
}

/// Sleeps for `time` on a timer macOS may not put off. False when the
/// timer couldn't be set.
#[cfg(target_os = "macos")]
fn sleep_on_time(queue: &std::os::fd::OwnedFd, time: Duration) -> bool {
    use std::os::fd::AsRawFd;
    let timer = libc::kevent {
        ident: 1,
        filter: libc::EVFILT_TIMER,
        flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_ONESHOT,
        fflags: libc::NOTE_NSECONDS | libc::NOTE_CRITICAL,
        data: time.as_nanos().max(1) as isize,
        udata: std::ptr::null_mut(),
    };
    let mut fired = timer;
    // SAFETY: both pointers are to one valid `kevent` each, as the counts
    // say, and the queue is open for as long as it is borrowed.
    let n = unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            &timer,
            1,
            &mut fired,
            1,
            std::ptr::null(),
        )
    };
    n == 1 && fired.flags & libc::EV_ERROR == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn waits_until_the_deadline_or_a_message() {
        let pacer = Pacer::new();
        let (tx, rx) = mpsc::channel();
        let start = Instant::now();
        let got = pacer.recv(&rx, start + Duration::from_millis(30));
        assert_eq!(got, Err(RecvTimeoutError::Timeout));
        assert!(start.elapsed() >= Duration::from_millis(30));
        tx.send(7).unwrap();
        let start = Instant::now();
        assert_eq!(pacer.recv(&rx, start + Duration::from_secs(5)), Ok(7));
        assert!(start.elapsed() < Duration::from_secs(1));
        // A deadline already past still hands over what is waiting.
        tx.send(8).unwrap();
        assert_eq!(pacer.recv(&rx, start), Ok(8));
        drop(tx);
        assert_eq!(
            pacer.recv(&rx, Instant::now() + Duration::from_millis(20)),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    /// Forty waits of 20 ms take 0.8 s; where macOS is stretching ordinary
    /// waits they would take several seconds.
    #[cfg(target_os = "macos")]
    #[test]
    fn frames_are_on_time_on_macos() {
        let pacer = Pacer::new();
        let (_tx, rx) = mpsc::channel::<()>();
        let start = Instant::now();
        for _ in 0..40 {
            let _ = pacer.recv(&rx, Instant::now() + Duration::from_millis(20));
        }
        assert!(
            start.elapsed() < Duration::from_millis(1400),
            "{:?}",
            start.elapsed()
        );
    }
}
