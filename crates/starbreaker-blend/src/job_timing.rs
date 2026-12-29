//! Elapsed time for jobs whose nested Rayon work can run other jobs on the same worker.

use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::Rc;
use std::time::{Duration, Instant};

thread_local! {
    static FINISHED_JOB_TIME: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// Times a job on its current thread, excluding other timed jobs that run inside it.
pub struct JobTimer {
    start: Instant,
    finished_before: Duration,
    thread: PhantomData<Rc<()>>,
}

impl JobTimer {
    pub fn start() -> Self {
        Self {
            start: Instant::now(),
            finished_before: FINISHED_JOB_TIME.get(),
            thread: PhantomData,
        }
    }

    /// Elapsed time with completed nested jobs on this thread subtracted.
    pub fn elapsed(&self) -> Duration {
        let nested = FINISHED_JOB_TIME.get() - self.finished_before;
        self.start.elapsed() - nested
    }
}

impl Drop for JobTimer {
    fn drop(&mut self) {
        // Replace the contribution of descendants with this job's inclusive duration.
        FINISHED_JOB_TIME.set(self.finished_before + self.start.elapsed());
    }
}
