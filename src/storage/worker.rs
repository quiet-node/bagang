//! The threads that own the connections. Each takes jobs from one shared queue, in the order they arrive.
//!
//! A restore stops the threads after the jobs already queued and starts new ones on new connections. The queue stays, so a job submitted meanwhile waits and runs on the new connections (ADR-0011 decision 3).

use super::StorageError;
use rusqlite::Connection;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

/// One unit of work for a connection. It replies on its own oneshot channel.
pub(super) type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// What a thread takes from the queue.
enum Message {
    Job(Job),
    /// The thread that takes it closes its connection and ends.
    Stop,
}

/// Threads that each own one connection and share one queue of jobs.
pub(super) struct Worker {
    name: &'static str,
    jobs: Option<mpsc::Sender<Message>>,
    queue: Arc<Mutex<mpsc::Receiver<Message>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    /// False while the worker waits for a restore with no connection: a job submitted then is dropped.
    accepting: AtomicBool,
}

impl Worker {
    /// Starts one thread for each connection, named `name`.
    pub(super) fn start(
        name: &'static str,
        connections: Vec<Connection>,
    ) -> Result<Self, StorageError> {
        let worker = Self::closed(name);
        worker.resume(connections)?;
        Ok(worker)
    }

    /// A worker with no thread, which drops every job until [`Worker::resume`] gives it connections.
    pub(super) fn closed(name: &'static str) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            name,
            jobs: Some(sender),
            queue: Arc::new(Mutex::new(receiver)),
            threads: Mutex::new(Vec::new()),
            accepting: AtomicBool::new(false),
        }
    }

    /// Queues `job`. When the worker accepts no job, or its threads have stopped for good, the job is dropped with its reply sender, so its caller sees the reply channel close.
    pub(super) fn submit(&self, job: Job) {
        if !self.accepting.load(Ordering::Acquire) {
            return;
        }
        if let Some(jobs) = &self.jobs {
            // A send fails only when the queue is closed; the job is then dropped with its reply sender.
            let _ = jobs.send(Message::Job(job));
        }
    }

    /// Lets each thread finish the jobs queued before this call, then ends it and waits for it, so every connection is closed. Jobs submitted afterwards wait in the queue.
    pub(super) fn stop(&self) -> Result<(), StorageError> {
        let threads = std::mem::take(&mut *lock(&self.threads)?);
        if let Some(jobs) = &self.jobs {
            for _ in &threads {
                jobs.send(Message::Stop)
                    .map_err(|_| StorageError::Internal("the job queue is closed".into()))?;
            }
        }
        for thread in threads {
            thread
                .join()
                .map_err(|_| StorageError::Internal("a connection thread panicked".into()))?;
        }
        Ok(())
    }

    /// Starts one thread for each connection on the same queue, and accepts jobs.
    pub(super) fn resume(&self, connections: Vec<Connection>) -> Result<(), StorageError> {
        let mut threads = lock(&self.threads)?;
        for mut conn in connections {
            let queue = Arc::clone(&self.queue);
            let thread = thread::Builder::new()
                .name(self.name.to_owned())
                .spawn(move || {
                    while let Some(Message::Job(job)) = next(&queue) {
                        job(&mut conn);
                    }
                })
                .map_err(|error| StorageError::Internal(Box::new(error)))?;
            threads.push(thread);
        }
        self.accepting.store(true, Ordering::Release);
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, StorageError> {
    mutex
        .lock()
        .map_err(|_| StorageError::Internal("a connection thread panicked".into()))
}

/// Takes the next message from the shared queue, or `None` once the queue is closed.
fn next(queue: &Mutex<mpsc::Receiver<Message>>) -> Option<Message> {
    queue.lock().ok()?.recv().ok()
}

impl Drop for Worker {
    /// Closes the queue, lets each thread finish the jobs already queued, and waits for it, so every connection is closed when the worker is gone.
    fn drop(&mut self) {
        self.jobs = None;
        let threads = self
            .threads
            .get_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        for thread in threads {
            let _ = thread.join();
        }
    }
}
