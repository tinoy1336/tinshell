//! Off-loop sudo cache probes and password validation.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::state::CacheProbePurpose;
use crate::system::{
    PamPasswordValidator, PasswordValidator, SudoCommandProbe, SudoProbe, ValidationResult,
};

/// Poll interval while a system job is in flight, in milliseconds.
pub const WORKER_POLL_INTERVAL_MS: u64 = 16;

const WORKER_THREADS: usize = 2;

/// One bounded system job queued for a worker thread.
pub enum WorkerJob {
    Probe {
        seq: u64,
        id: u64,
        purpose: CacheProbePurpose,
    },
    Validate {
        seq: u64,
        id: u64,
        password: String,
    },
}

/// Result produced by a system job; carries no password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerResult {
    Probed {
        seq: u64,
        id: u64,
        purpose: CacheProbePurpose,
        valid: bool,
    },
    Validated {
        seq: u64,
        id: u64,
        result: ValidationResult,
    },
}

/// Non-blocking handoff to the system worker.
pub trait SystemDispatcher {
    fn probe_cache(&mut self, seq: u64, id: u64, purpose: CacheProbePurpose);
    fn validate_password(&mut self, seq: u64, id: u64, password: String);
    fn try_results(&mut self) -> Vec<WorkerResult>;
}

/// Fixed two-thread pool running sudo probes and PAM validation off the loop.
///
/// Each job bounds itself to eight seconds through its own timeout. Jobs are
/// bounded by the dialog state: one validation or probe at a time.
#[derive(Debug)]
pub struct BackgroundDispatcher {
    sender: Option<Sender<WorkerJob>>,
    receiver: Receiver<WorkerResult>,
}

impl Default for BackgroundDispatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl BackgroundDispatcher {
    pub fn new() -> Self {
        let (_sender, receiver) = channel();
        Self {
            sender: None,
            receiver,
        }
    }

    fn sender(&mut self) -> Option<&Sender<WorkerJob>> {
        if self.sender.is_none() {
            let (sender, job_receiver) = channel::<WorkerJob>();
            let (result_sender, result_receiver) = channel();
            self.receiver = result_receiver;
            let shared = Arc::new(Mutex::new(job_receiver));
            for index in 0..WORKER_THREADS {
                let jobs = Arc::clone(&shared);
                let results = result_sender.clone();
                let spawned = thread::Builder::new()
                    .name(format!("promptd-system-{index}"))
                    .spawn(move || worker_loop(jobs, results));
                if spawned.is_err() {
                    break;
                }
            }
            self.sender = Some(sender);
        }
        self.sender.as_ref()
    }
}

fn worker_loop(jobs: Arc<Mutex<Receiver<WorkerJob>>>, results: Sender<WorkerResult>) {
    loop {
        let job = {
            let Ok(receiver) = jobs.lock() else {
                break;
            };
            match receiver.recv() {
                Ok(job) => job,
                Err(_) => break,
            }
        };
        let result = match job {
            WorkerJob::Probe { seq, id, purpose } => {
                let valid = SudoCommandProbe.cache_valid();
                WorkerResult::Probed {
                    seq,
                    id,
                    purpose,
                    valid,
                }
            }
            WorkerJob::Validate { seq, id, password } => {
                let result = PamPasswordValidator::new().validate(&password);
                WorkerResult::Validated { seq, id, result }
            }
        };
        if results.send(result).is_err() {
            break;
        }
    }
}

impl SystemDispatcher for BackgroundDispatcher {
    fn probe_cache(&mut self, seq: u64, id: u64, purpose: CacheProbePurpose) {
        if let Some(sender) = self.sender() {
            let _ = sender.send(WorkerJob::Probe { seq, id, purpose });
        }
    }

    fn validate_password(&mut self, seq: u64, id: u64, password: String) {
        if let Some(sender) = self.sender() {
            let _ = sender.send(WorkerJob::Validate { seq, id, password });
        }
    }

    fn try_results(&mut self) -> Vec<WorkerResult> {
        let mut results = Vec::new();
        while let Ok(result) = self.receiver.try_recv() {
            results.push(result);
        }
        results
    }
}
