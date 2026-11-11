//! A script on its own thread, with the watchdog
//! (`features/script-runtime.md` → Execution model, Watchdog).
//!
//! The thread owns the Lua state. The caller submits a [`Job`] to each
//! worker, so they run in parallel, then [`Worker::wait`]s for each in layer
//! order. A call that doesn't return within the watchdog time marks the
//! worker hung: the caller drops it, and the thread is abandoned, because a
//! running LuaJIT trace can't be interrupted safely. An abandoned thread
//! keeps burning a core until it returns on its own (or the app exits);
//! [`abandoned`] counts them.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use crate::decl::Info;
use crate::draw::DrawList;
use crate::sandbox::Options;
use crate::script::{FrameInputs, Script, ScriptError};

/// The watchdog time in the preview.
pub const PREVIEW_WATCHDOG: Duration = Duration::from_secs(2);
/// The watchdog time in export.
pub const EXPORT_WATCHDOG: Duration = Duration::from_secs(10);

/// Abandoned threads still running.
static ABANDONED: AtomicUsize = AtomicUsize::new(0);

/// How many abandoned (hung) script threads are still running.
pub fn abandoned() -> usize {
    ABANDONED.load(Ordering::Relaxed)
}

/// Work for a worker.
#[derive(Debug)]
pub enum Job {
    /// Loads or hot-reloads a version of the script. `dir` is its folder,
    /// which `load_image` paths are relative to.
    Load {
        name: String,
        source: String,
        dir: Option<PathBuf>,
    },
    /// Optionally starts fresh from the last good version and calls
    /// `init()`, then calls `update` for each frame in order. Stops at the
    /// first error.
    Run {
        restart: bool,
        init: Option<Box<FrameInputs>>,
        updates: Vec<FrameInputs>,
    },
    /// Calls `draw()`.
    Draw(Box<FrameInputs>),
}

/// What a job gave.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Loaded(Info),
    Ran,
    Drew(DrawList),
}

/// A finished job: its outcome and what the script printed meanwhile.
#[derive(Clone, Debug)]
pub struct Reply {
    pub result: Result<Outcome, ScriptError>,
    pub log: Vec<String>,
    /// The asset files the script loads ([`Script::assets`]); set after a
    /// load.
    pub assets: Option<BTreeSet<PathBuf>>,
}

/// The call didn't return within the watchdog time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hung;

enum Msg {
    /// One lifecycle call returned, and the job goes on. Restarts the
    /// watchdog, which times single calls.
    Progress,
    Done(Reply),
}

/// A script's thread.
pub struct Worker {
    jobs: Option<Sender<Job>>,
    msgs: Receiver<Msg>,
    /// Set when the worker is abandoned. With [`Options::cancel`], also
    /// stops interpreted code.
    abandoned: Arc<AtomicBool>,
    busy: bool,
    hung: bool,
}

impl Worker {
    /// Starts a thread for a script layer. `seed` is the layer's seed.
    /// `options.cancel` is replaced by the worker's own flag.
    pub fn spawn(label: &str, seed: u64, options: Options) -> Self {
        let (jobs, job_rx) = mpsc::channel::<Job>();
        let (msg_tx, msgs) = mpsc::channel();
        let abandoned = Arc::new(AtomicBool::new(false));
        let flag = abandoned.clone();
        let options = Options {
            cancel: options.cancel.map(|_| flag.clone()),
            ..options
        };
        let spawned = thread::Builder::new()
            .name(format!("script {label}"))
            .spawn(move || {
                run(seed, options, &job_rx, &msg_tx);
                if flag.load(Ordering::Relaxed) {
                    ABANDONED.fetch_sub(1, Ordering::Relaxed);
                }
            });
        // Without a thread the channel is closed: every job fails in `wait`.
        let jobs = spawned.ok().map(|_| jobs);
        Self {
            jobs,
            msgs,
            abandoned,
            busy: false,
            hung: false,
        }
    }

    /// Starts a job. Wait for it with [`Worker::wait`] before the next one.
    pub fn submit(&mut self, job: Job) {
        debug_assert!(!self.busy, "one job at a time");
        debug_assert!(!self.hung, "a hung worker takes no jobs");
        if let Some(jobs) = &self.jobs {
            // A send error means the thread is gone; `wait` reports it.
            let _ = jobs.send(job);
        }
        self.busy = true;
    }

    /// Whether a job is running.
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// Waits for the running job. Each lifecycle call gets `watchdog`; if
    /// one takes longer, the worker is hung from then on.
    pub fn wait(&mut self, watchdog: Duration) -> Result<Reply, Hung> {
        if self.hung {
            return Err(Hung);
        }
        loop {
            match self.msgs.recv_timeout(watchdog) {
                Ok(Msg::Progress) => {}
                Ok(Msg::Done(reply)) => {
                    self.busy = false;
                    return Ok(reply);
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.hung = true;
                    return Err(Hung);
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.busy = false;
                    return Ok(Reply {
                        result: Err(ScriptError::new("the script's thread stopped")),
                        log: Vec::new(),
                        assets: None,
                    });
                }
            }
        }
    }

    /// Submits a job and waits for it.
    pub fn call(&mut self, job: Job, watchdog: Duration) -> Result<Reply, Hung> {
        self.submit(job);
        self.wait(watchdog)
    }

    pub fn is_hung(&self) -> bool {
        self.hung
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // A thread still in a call when its worker goes away is abandoned:
        // nobody waits for it, and it exits once the call returns.
        // Counted before the flag is set, so the thread's decrement can't
        // come first.
        if self.busy && !self.abandoned.load(Ordering::Relaxed) {
            ABANDONED.fetch_add(1, Ordering::Relaxed);
            self.abandoned.store(true, Ordering::Relaxed);
        }
        // Dropping `jobs` ends an idle thread's loop.
        self.jobs = None;
    }
}

/// The thread's loop: runs jobs until the worker is dropped.
fn run(seed: u64, options: Options, jobs: &Receiver<Job>, msgs: &Sender<Msg>) {
    let mut script = Script::new(seed, options);
    while let Ok(job) = jobs.recv() {
        let mut assets = None;
        let result = match job {
            Job::Load { name, source, dir } => {
                script.set_dir(dir.as_deref());
                let loaded = script.load(&name, &source).cloned().map(Outcome::Loaded);
                assets = Some(script.assets());
                loaded
            }
            Job::Run {
                restart,
                init,
                updates,
            } => run_frames(&mut script, restart, init.as_deref(), &updates, msgs),
            Job::Draw(inputs) => script.draw(&inputs).map(Outcome::Drew),
        };
        let log = script.take_log();
        let reply = Reply {
            result,
            log,
            assets,
        };
        if msgs.send(Msg::Done(reply)).is_err() {
            return;
        }
    }
}

fn run_frames(
    script: &mut Script,
    restart: bool,
    init: Option<&FrameInputs>,
    updates: &[FrameInputs],
    msgs: &Sender<Msg>,
) -> Result<Outcome, ScriptError> {
    if restart {
        script.restart()?;
        let _ = msgs.send(Msg::Progress);
    }
    if let Some(inputs) = init {
        script.init(inputs)?;
        let _ = msgs.send(Msg::Progress);
    }
    for inputs in updates {
        script.update(inputs)?;
        let _ = msgs.send(Msg::Progress);
    }
    Ok(Outcome::Ran)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(300);

    fn inputs(frame: u64) -> FrameInputs {
        FrameInputs {
            n: frame,
            frame,
            fps: 30,
            ..FrameInputs::default()
        }
    }

    fn test_options() -> Options {
        Options {
            jit_off: true,
            cancel: Some(Arc::default()),
            ..Options::default()
        }
    }

    fn load(w: &mut Worker, source: &str) -> Result<Outcome, ScriptError> {
        let job = Job::Load {
            name: "w.lua".into(),
            source: source.into(),
            dir: None,
        };
        w.call(job, SHORT).unwrap().result
    }

    #[test]
    fn runs_jobs_in_order() {
        let mut w = Worker::spawn("t", 1, test_options());
        let loaded = load(
            &mut w,
            "params = { a = {1} }\nfunction init() n = 0 end\nfunction update() n = n + 1 end\nfunction draw() print(n) end",
        );
        assert!(matches!(loaded, Ok(Outcome::Loaded(i)) if i.params.len() == 1));
        let run = Job::Run {
            restart: true,
            init: Some(Box::new(inputs(0))),
            updates: (0..5).map(inputs).collect(),
        };
        assert_eq!(w.call(run, SHORT).unwrap().result, Ok(Outcome::Ran));
        let drawn = w.call(Job::Draw(Box::new(inputs(4))), SHORT).unwrap();
        assert_eq!(drawn.result, Ok(Outcome::Drew(DrawList::default())));
        assert_eq!(drawn.log, ["5"]);
    }

    #[test]
    fn errors_come_back_as_replies() {
        let mut w = Worker::spawn("t", 1, test_options());
        assert!(load(&mut w, "x = ").is_err());
        load(&mut w, "function update() error('nope') end").unwrap();
        let run = Job::Run {
            restart: false,
            init: None,
            updates: vec![inputs(0)],
        };
        let e = w.call(run, SHORT).unwrap().result.unwrap_err();
        assert_eq!(e.message, "w.lua:1: nope");
    }

    #[test]
    fn watchdog_marks_an_endless_draw_hung() {
        let mut w = Worker::spawn("t", 1, test_options());
        load(&mut w, "function draw() while true do end end").unwrap();
        let before = abandoned();
        assert_eq!(
            w.call(Job::Draw(Box::new(inputs(0))), SHORT).err(),
            Some(Hung)
        );
        assert!(w.is_hung());
        drop(w);
        // With the JIT off the cancel hook stops the loop, and the thread
        // leaves the count again.
        for _ in 0..100 {
            if abandoned() == before {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(abandoned(), before);
    }

    #[test]
    fn slow_but_progressing_runs_are_not_hung() {
        let mut w = Worker::spawn("t", 1, test_options());
        // Each update takes a while; the whole run is longer than the
        // watchdog, but no single call is.
        load(
            &mut w,
            "function update() local x = 0 for i = 1, 5000000 do x = x + i end end",
        )
        .unwrap();
        let run = Job::Run {
            restart: false,
            init: None,
            updates: (0..20).map(inputs).collect(),
        };
        let reply = w.call(run, Duration::from_millis(400)).unwrap();
        assert_eq!(reply.result, Ok(Outcome::Ran));
    }
}
