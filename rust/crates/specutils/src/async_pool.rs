// Ported from: SpecUtils/SpecUtilsAsync.h, src/SpecUtilsAsync.cpp

use std::fmt;
#[cfg(not(feature = "no-threading"))]
use std::sync::{LazyLock, Mutex};

use crate::{Result, SpecUtilsError};

#[cfg(not(feature = "no-threading"))]
static LOGICAL_CPU_CORES: LazyLock<usize> = LazyLock::new(|| {
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
});

/// Returns the number of logical CPU cores (returns 1 when `no-threading` is enabled).
// Ported from: src/SpecUtilsAsync.cpp:num_logical_cpu_cores
pub fn num_logical_cpu_cores() -> usize {
    #[cfg(feature = "no-threading")]
    {
        1
    }
    #[cfg(not(feature = "no-threading"))]
    {
        *LOGICAL_CPU_CORES
    }
}

/// Returns the number of physical CPU cores (falls back to logical cores on platforms where
/// physical core count is unavailable without platform-specific FFI).
// Ported from: src/SpecUtilsAsync.cpp:num_physical_cpu_cores
pub fn num_physical_cpu_cores() -> usize {
    num_logical_cpu_cores()
}

/// Executes a batch of jobs asynchronously across worker threads (or serially when `no-threading`
/// is enabled). Empties `jobs_to_do` upon completion.
// Ported from: SpecUtils/SpecUtilsAsync.h:do_asyncronous_work
pub fn do_asynchronous_work<F>(jobs_to_do: &mut Vec<F>, use_only_physical_cores: bool)
where
    F: FnOnce() + Send,
{
    if jobs_to_do.is_empty() {
        return;
    }

    #[cfg(feature = "no-threading")]
    {
        let _ = use_only_physical_cores;
        for job in jobs_to_do.drain(..) {
            job();
        }
    }

    #[cfg(not(feature = "no-threading"))]
    {
        let max_threads = if use_only_physical_cores {
            num_physical_cpu_cores()
        } else {
            num_logical_cpu_cores()
        };
        let nthread = jobs_to_do.len().min(max_threads).max(1);
        if nthread <= 1 {
            while let Some(job) = jobs_to_do.pop() {
                job();
            }
            return;
        }

        let queue = Mutex::new(std::mem::take(jobs_to_do));
        std::thread::scope(|s| {
            for _ in 0..nthread {
                s.spawn(|| {
                    loop {
                        let next_job = {
                            let Ok(mut guard) = queue.lock() else {
                                break;
                            };
                            guard.pop()
                        };
                        match next_job {
                            Some(job) => job(),
                            None => break,
                        }
                    }
                });
            }
        });
    }
}

/// Maps `f` over `items` in parallel across CPU cores when `items.len() >= min_parallel`
/// (or serially under `no-threading`), providing each worker thread with reusable local state
/// initialized by `init` and preserving exact input order.
pub(crate) fn parallel_map_with_init<T, R, S, I, F>(
    items: &[T],
    min_parallel: usize,
    init: I,
    f: F,
) -> Vec<R>
where
    T: Sync,
    R: Send,
    I: Fn() -> S + Sync,
    F: Fn(&mut S, &T) -> R + Sync,
{
    #[cfg(feature = "no-threading")]
    {
        let _ = min_parallel;
        let mut state = init();
        items.iter().map(|item| f(&mut state, item)).collect()
    }
    #[cfg(not(feature = "no-threading"))]
    {
        let n = items.len();
        if n < min_parallel {
            let mut state = init();
            return items.iter().map(|item| f(&mut state, item)).collect();
        }
        let nthreads = num_logical_cpu_cores().min(n);
        if nthreads <= 1 {
            let mut state = init();
            return items.iter().map(|item| f(&mut state, item)).collect();
        }
        let chunk_size = n.div_ceil(nthreads);
        let chunks: Vec<Vec<R>> = std::thread::scope(|s| {
            let handles: Vec<_> = items
                .chunks(chunk_size)
                .map(|chunk| {
                    s.spawn(|| {
                        let mut state = init();
                        chunk
                            .iter()
                            .map(|item| f(&mut state, item))
                            .collect::<Vec<R>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });
        let mut out = Vec::with_capacity(n);
        for chunk in chunks {
            out.extend(chunk);
        }
        out
    }
}

/// Maps `f` over `items` in parallel across CPU cores when `items.len() >= min_parallel`
/// (or serially under `no-threading`), preserving exact input order.
pub(crate) fn parallel_map<T, R, F>(items: &[T], min_parallel: usize, f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    parallel_map_with_init(items, min_parallel, || (), |(), item| f(item))
}

type BoxedJob = Box<dyn FnOnce() -> Result<()> + Send>;

/// Simple worker pool that collects posted jobs and executes them upon [`ThreadPool::join`],
/// propagating any error returned by a worker.
// Ported from: SpecUtils/SpecUtilsAsync.h:ThreadPool, src/SpecUtilsAsync.cpp:ThreadPool
#[derive(Default)]
pub struct ThreadPool {
    jobs: Vec<BoxedJob>,
    pending_error: Option<SpecUtilsError>,
}

impl fmt::Debug for ThreadPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadPool")
            .field("queued_jobs", &self.jobs.len())
            .field("has_pending_error", &self.pending_error.is_some())
            .finish()
    }
}

impl ThreadPool {
    /// Creates an empty thread pool.
    pub fn new() -> Self {
        Self::default()
    }

    /// Posts a fallible job to the pool.
    pub fn post<F>(&mut self, worker: F)
    where
        F: FnOnce() -> Result<()> + Send + 'static,
    {
        #[cfg(feature = "no-threading")]
        {
            if let Err(err) = worker() {
                self.pending_error = Some(err);
            }
        }
        #[cfg(not(feature = "no-threading"))]
        {
            self.jobs.push(Box::new(worker));
        }
    }

    /// Posts an infallible job to the pool.
    pub fn post_infallible<F>(&mut self, worker: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.post(move || {
            worker();
            Ok(())
        });
    }

    /// Runs all queued jobs and waits for completion, returning the last error encountered (if any).
    pub fn join(&mut self) -> Result<()> {
        #[cfg(not(feature = "no-threading"))]
        {
            if !self.jobs.is_empty() {
                let err_slot: Mutex<Option<SpecUtilsError>> = Mutex::new(None);
                let jobs = std::mem::take(&mut self.jobs);
                let queue = Mutex::new(jobs);
                let nthread = num_logical_cpu_cores().max(1);

                std::thread::scope(|s| {
                    for _ in 0..nthread {
                        s.spawn(|| {
                            loop {
                                let next_job = {
                                    let Ok(mut guard) = queue.lock() else {
                                        break;
                                    };
                                    guard.pop()
                                };
                                let Some(job) = next_job else {
                                    break;
                                };
                                if let Err(err) = job()
                                    && let Ok(mut eguard) = err_slot.lock()
                                {
                                    *eguard = Some(err);
                                }
                            }
                        });
                    }
                });

                if let Ok(mut eguard) = err_slot.lock()
                    && let Some(err) = eguard.take()
                {
                    self.pending_error = Some(err);
                }
            }
        }

        if let Some(err) = self.pending_error.take() {
            return Err(err);
        }
        Ok(())
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn thread_pool_runs_all_jobs_and_propagates_error() {
        assert!(num_logical_cpu_cores() >= 1);
        assert!(num_physical_cpu_cores() >= 1);

        let counter = Arc::new(AtomicUsize::new(0));
        let mut pool = ThreadPool::new();
        for _ in 0..16 {
            let c = Arc::clone(&counter);
            pool.post_infallible(move || {
                c.fetch_add(1, Ordering::Relaxed);
            });
        }
        pool.join().unwrap();
        assert_eq!(counter.load(Ordering::Relaxed), 16);

        pool.post(|| Err(SpecUtilsError::Parse("boom".to_owned())));
        let err = pool.join().unwrap_err();
        assert_eq!(err.to_string(), "boom");
        // Subsequent join succeeds once error is consumed.
        pool.join().unwrap();
    }
}
