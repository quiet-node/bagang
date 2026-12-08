//! The threads that own the connections. Each takes jobs from one shared queue, in the order they arrive.

use super::StorageError;
use rusqlite::Connection;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

/// One unit of work for a connection. It replies on its own oneshot channel.
pub(super) type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// Threads that each own one connection and share one queue of jobs.
pub(super) struct Worker {
    jobs: Option<mpsc::Sender<Job>>,
    threads: Vec<JoinHandle<()>>,
}

impl Worker {
    /// Starts one thread for each connection, named `name`.
    pub(super) fn start(name: &str, connections: Vec<Connection>) -> Result<Self, StorageError> {
        let (sender, receiver) = mpsc::channel::<Job>();
        let receiver = Arc::new(Mutex::new(receiver));
        let mut worker = Self {
            jobs: Some(sender),
            threads: Vec::with_capacity(connections.len()),
        };
        for mut conn in connections {
            let receiver = Arc::clone(&receiver);
            let thread = thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || {
                    while let Some(job) = next_job(&receiver) {
                        job(&mut conn);
                    }
                })
                .map_err(|error| StorageError::Internal(Box::new(error)))?;
            worker.threads.push(thread);
        }
        Ok(worker)
    }

    /// Queues `job`. When the threads have stopped, the job is dropped with its reply sender, so its caller sees the reply channel close.
    pub(super) fn submit(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            // A send fails only when every thread has stopped; the job is then dropped with its reply sender.
            let _ = jobs.send(job);
        }
    }
}

/// Takes the next job from the shared queue, or `None` once the queue is closed.
fn next_job(receiver: &Mutex<mpsc::Receiver<Job>>) -> Option<Job> {
    receiver.lock().ok()?.recv().ok()
}

impl Drop for Worker {
    /// Closes the queue, lets each thread finish the jobs already queued, and waits for it, so every connection is closed when the worker is gone.
    fn drop(&mut self) {
        self.jobs = None;
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
