//! Host-side scheduling for one background desktop compiler.
use crate::{native::CodeBudget, trace, CompileError, CompileTarget, NativeCode};
use std::{
    collections::{BTreeSet, VecDeque},
    io,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Arc,
    },
    thread,
};

/// Identity allocated by a compiler for one registered mount.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MountId(u64);

static NEXT_MOUNT: AtomicU64 = AtomicU64::new(0);

/// Completed compile request. The host checks the input's revision on activation.
pub struct CompileReply<T> {
    /// Mount that requested the compile.
    pub mount: MountId,
    /// The frozen input and revision identity used by the worker.
    pub input: T,
    /// Finalized executable body, or a reason to keep interpreting.
    pub code: Result<NativeCode, CompileError>,
    /// Host wall-clock duration spent compiling this job on the worker.
    /// Includes compilation that returns an error. Excludes time in the
    /// request queue, reply delivery and VM activation.
    #[cfg(feature = "compile-timing")]
    pub worker_compile_time: std::time::Duration,
}

/// Outcome of offering the scheduler one turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dispatch {
    /// Compilation or its unread reply still occupies the worker slot.
    Busy,
    /// No mount supplied an input.
    Idle,
    /// A request was sent to the worker.
    Submitted(MountId),
    /// The input exceeds the configured byte limit.
    Oversized(MountId),
}

struct Job<T> {
    mount: MountId,
    input: T,
    source: Arc<[u8]>,
    target: CompileTarget,
}

/// One background compiler shared by several live mounts.
///
/// Pending entries hold mount IDs. The host supplies a frozen input only
/// when that mount gets a turn, so superseded saves retain no queued source.
/// Each worker owns at most one input or undrained reply. Activation is still
/// subject to the VM's exact-revision check.
pub struct PlayerCompiler<T> {
    mounts: BTreeSet<MountId>,
    queued: VecDeque<MountId>,
    running: bool,
    input_limit: usize,
    code_budget: Arc<CodeBudget>,
    jobs: SyncSender<Job<T>>,
    replies: Receiver<CompileReply<T>>,
}

impl<T: Send + 'static> PlayerCompiler<T> {
    /// Start a worker with separate limits for frozen source and code mappings.
    ///
    /// Code pages stay charged while a reply or an installed callback owns
    /// them. A code budget failure returns a compile error to the host.
    pub fn new(input_limit: usize, code_limit: usize) -> io::Result<Self> {
        Self::with_compiler(input_limit, code_limit, trace::compile)
    }

    fn with_compiler(
        input_limit: usize,
        code_limit: usize,
        compile: impl Fn(&[u8], Arc<CodeBudget>) -> Result<NativeCode, CompileError> + Send + 'static,
    ) -> io::Result<Self> {
        let (jobs, incoming) = mpsc::sync_channel::<Job<T>>(1);
        let (outgoing, replies) = mpsc::sync_channel(1);
        let code_budget = Arc::new(CodeBudget::new(code_limit));
        let budget = Arc::clone(&code_budget);
        thread::Builder::new()
            .name("rustia-player-jit".into())
            .spawn(move || {
                while let Ok(job) = incoming.recv() {
                    let budget = Arc::clone(&budget);
                    #[cfg(feature = "compile-timing")]
                    let started = std::time::Instant::now();
                    let code = match job.target {
                        CompileTarget::Export => compile(&job.source, budget),
                        CompileTarget::Initializer => {
                            trace::compile_initializer(&job.source, budget)
                        }
                        CompileTarget::Prototype(index) => {
                            trace::compile_prototype(&job.source, budget, index)
                        }
                    };
                    #[cfg(feature = "compile-timing")]
                    let worker_compile_time = started.elapsed();
                    if outgoing
                        .send(CompileReply {
                            mount: job.mount,
                            input: job.input,
                            code,
                            #[cfg(feature = "compile-timing")]
                            worker_compile_time,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            mounts: BTreeSet::new(),
            queued: VecDeque::new(),
            running: false,
            input_limit,
            code_budget,
            jobs,
            replies,
        })
    }

    /// Page-rounded bytes held by pending and installed native bodies.
    pub fn code_bytes(&self) -> usize {
        self.code_budget.used()
    }

    /// Register a mount with this compiler.
    pub fn register(&mut self) -> io::Result<MountId> {
        let mount = MountId(
            NEXT_MOUNT
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
                .map_err(|_| io::Error::other("compiler mount IDs exhausted"))?,
        );
        self.mounts.insert(mount);
        Ok(mount)
    }

    /// Remove a mount and any pending turn. An in-flight reply is discarded.
    pub fn unregister(&mut self, mount: MountId) {
        self.mounts.remove(&mount);
        self.queued.retain(|&queued| queued != mount);
    }

    /// Give a mount one turn. Repeated requests preserve its place in line.
    pub fn queue(&mut self, mount: MountId) {
        if self.mounts.contains(&mount) && !self.queued.contains(&mount) {
            self.queued.push_back(mount);
        }
    }

    /// Supply at most one current input from the front of the ready queue.
    ///
    /// The callback should fetch that mount's current frozen source. Return
    /// `None` if all its work is complete. A host with more work can queue
    /// the mount again at the tail. This call never waits on the worker.
    pub fn dispatch(
        &mut self,
        mut current: impl FnMut(MountId) -> Option<(T, Arc<[u8]>)>,
    ) -> io::Result<Dispatch> {
        self.dispatch_target(|mount| {
            current(mount).map(|(input, source)| (input, source, CompileTarget::Export))
        })
    }

    /// Dispatch a mount's selected compilation target without waiting.
    pub fn dispatch_target(
        &mut self,
        mut current: impl FnMut(MountId) -> Option<(T, Arc<[u8]>, CompileTarget)>,
    ) -> io::Result<Dispatch> {
        if self.running {
            return Ok(Dispatch::Busy);
        }
        while let Some(mount) = self.queued.pop_front() {
            let Some((input, source, target)) = current(mount) else {
                continue;
            };
            if source.len() > self.input_limit {
                return Ok(Dispatch::Oversized(mount));
            }
            self.jobs
                .try_send(Job {
                    mount,
                    input,
                    source,
                    target,
                })
                .map_err(|_| io::Error::other("background compiler stopped accepting work"))?;
            self.running = true;
            return Ok(Dispatch::Submitted(mount));
        }
        Ok(Dispatch::Idle)
    }

    /// Take a finished reply without waiting.
    pub fn try_reply(&mut self) -> io::Result<Option<CompileReply<T>>> {
        if !self.running {
            return Ok(None);
        }
        match self.replies.try_recv() {
            Ok(reply) => {
                self.running = false;
                Ok(self.mounts.contains(&reply.mount).then_some(reply))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                self.running = false;
                Err(io::Error::other(
                    "background compiler stopped before replying",
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn input(bytes: &[u8]) -> (Vec<u8>, Arc<[u8]>) {
        (bytes.to_vec(), Arc::from(bytes))
    }

    fn drain(worker: &mut PlayerCompiler<Vec<u8>>) -> Option<CompileReply<Vec<u8>>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.running {
            let reply = worker.try_reply().unwrap();
            if reply.is_some() {
                return reply;
            }
            assert!(Instant::now() < deadline, "worker did not reply");
            thread::yield_now();
        }
        None
    }

    #[test]
    fn repeated_saves_preserve_fair_turns_and_dispatch_only_latest_bytes() {
        let (started, notice) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let mut worker = PlayerCompiler::with_compiler(16, 64 * 1024, move |bytes, _| {
            started.send(bytes.to_vec()).unwrap();
            blocked.recv().unwrap();
            Err(CompileError::Unsupported)
        })
        .unwrap();
        let a = worker.register().unwrap();
        let b = worker.register().unwrap();
        worker.queue(a);
        assert_eq!(
            worker.dispatch(|_| Some(input(b"original"))).unwrap(),
            Dispatch::Submitted(a)
        );
        assert_eq!(
            notice.recv_timeout(Duration::from_secs(5)).unwrap(),
            b"original"
        );

        worker.queue(b);
        for _ in 0..100 {
            worker.queue(a);
        }
        assert_eq!(worker.queued, [b, a]);
        assert_eq!(
            worker
                .dispatch(|_| panic!("should not capture bytes while busy"))
                .unwrap(),
            Dispatch::Busy
        );
        release.send(()).unwrap();
        assert_eq!(drain(&mut worker).unwrap().input, b"original");

        assert_eq!(
            worker.dispatch(|_| Some(input(b"other"))).unwrap(),
            Dispatch::Submitted(b)
        );
        assert_eq!(
            notice.recv_timeout(Duration::from_secs(5)).unwrap(),
            b"other"
        );
        release.send(()).unwrap();
        assert_eq!(drain(&mut worker).unwrap().mount, b);
        assert_eq!(
            worker.dispatch(|_| Some(input(b"latest"))).unwrap(),
            Dispatch::Submitted(a)
        );
        assert_eq!(
            notice.recv_timeout(Duration::from_secs(5)).unwrap(),
            b"latest"
        );
        worker.unregister(a);
        release.send(()).unwrap();
        assert!(drain(&mut worker).is_none());
        assert_eq!(
            worker.dispatch(|_| panic!("closed mount queued")).unwrap(),
            Dispatch::Idle
        );
    }

    #[cfg(feature = "compile-timing")]
    #[test]
    fn rejected_compile_reply_reports_worker_time() {
        let (phase, observed) = mpsc::channel();
        let mut worker = PlayerCompiler::with_compiler(16, 64 * 1024, move |_, _| {
            let started = Instant::now();
            thread::sleep(Duration::from_millis(1));
            let elapsed = started.elapsed();
            assert!(
                !elapsed.is_zero(),
                "the test must exercise a nonzero interval"
            );
            phase.send(elapsed).unwrap();
            Err(CompileError::Unsupported)
        })
        .unwrap();
        let mount = worker.register().unwrap();
        worker.queue(mount);
        assert_eq!(
            worker.dispatch(|_| Some(input(b"unsupported"))).unwrap(),
            Dispatch::Submitted(mount)
        );

        let reply = drain(&mut worker).unwrap();
        assert_eq!(reply.mount, mount);
        assert!(matches!(reply.code, Err(CompileError::Unsupported)));
        assert!(reply.worker_compile_time >= observed.recv().unwrap());
    }

    #[test]
    fn oversized_input_leaves_worker_available_for_the_next_mount() {
        let mut worker = PlayerCompiler::<Vec<u8>>::new(4, 64 * 1024).unwrap();
        let a = worker.register().unwrap();
        let b = worker.register().unwrap();
        worker.queue(a);
        worker.queue(b);
        assert_eq!(
            worker.dispatch(|_| Some(input(b"     "))).unwrap(),
            Dispatch::Oversized(a)
        );
        assert_eq!(
            worker.dispatch(|_| Some(input(b"    "))).unwrap(),
            Dispatch::Submitted(b)
        );
        assert!(matches!(
            drain(&mut worker).unwrap().code,
            Err(CompileError::Unsupported)
        ));
    }
}
