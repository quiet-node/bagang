//! The threads that own the connections. Each takes jobs from one shared queue, in the order they arrive.

use super::StorageError;
use rusqlite::Connection;
use std::sync::mpsc;
use std::thread::JoinHandle;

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
        let _ = (name, connections);
        todo!()
    }

    /// Queues `job`. When the threads have stopped, the job is dropped with its reply sender, so its caller sees the reply channel close.
    pub(super) fn submit(&self, job: Job) {
        let _ = (job, &self.jobs, &self.threads);
        todo!()
    }
}
