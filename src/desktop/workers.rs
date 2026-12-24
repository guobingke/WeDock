use super::*;
use std::sync::atomic::AtomicBool;
use std::thread::{self, JoinHandle};

static STOPPING: AtomicBool = AtomicBool::new(false);
thread_local! {
    static WORKERS: RefCell<Vec<JoinHandle<()>>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn stopping() -> bool {
    STOPPING.load(Ordering::Acquire)
}

pub(crate) fn spawn_worker(job: impl FnOnce() + Send + 'static) {
    let worker = thread::spawn(job);
    WORKERS.with(|workers| {
        let mut workers = workers.borrow_mut();
        workers.retain(|w| !w.is_finished());
        workers.push(worker);
    });
}

// App has already dropped all senders and signalled its condition variables.
// Wait only for responsive workers: UIA and PrintWindow can block inside a peer.
pub(crate) fn finish_workers() {
    STOPPING.store(true, Ordering::Release);
    let workers = WORKERS.with(RefCell::take);
    let start = Instant::now();
    while workers.iter().any(|w| !w.is_finished()) && start.elapsed() < Duration::from_millis(450) {
        thread::sleep(Duration::from_millis(5));
    }
    for worker in workers {
        if worker.is_finished() && worker.join().is_err() {
            eprintln!("WeDock worker exited unexpectedly");
        }
    }
}
