//! Jobs on the machine of the runner. `ash` starts them, looks after them and
//! folds what they print. This adds who has asked for them, by which request, and
//! under which name.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use ash::embed::{Command, Host, Run};
use ash::output::{self, Target};
use ash::record::Record;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::files;
use crate::model::{Error, ErrorCode, VERSION, exit};
use crate::request::{self, Answer, Caller, Context, Form, Job, Lines};

const DEFAULT_MAX_CHARS: usize = 8000;
/// For lines that somebody has asked for by their numbers, as in `ash`.
const RANGE_MAX_CHARS: usize = 30_000;
/// How long a request is known after its job has ended. The log goes then too.
const KEPT: Duration = Duration::from_secs(7 * 24 * 3600);
const SWEEP_EVERY: Duration = Duration::from_secs(3600);
/// What the supervisor of a job may take to write its record, if the runner that
/// has started it was killed at the same moment.
const PATIENCE: Duration = Duration::from_secs(5);
/// The variable of a job that has the request in it.
const TAG: &str = "ARC_REQUEST";
/// Runs that `arc status` lists.
const LISTED: usize = 5;

/// What is known of a request, in a file with its name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    schema: u32,
    pub request: String,
    pub caller: Caller,
    /// Of a job that `arc start` has started.
    pub name: Option<String>,
    /// The build whose supervisor looks after it.
    pub version: String,
    /// `None` until it has started.
    pub run: Option<u64>,
}

/// A run with what `arc` knows of it.
pub struct Known {
    pub run: Run,
    /// `None` if the entry is damaged.
    pub entry: Option<Entry>,
}

impl Known {
    fn is_of(&self, caller: &Caller) -> bool {
        let entry = self.entry.as_ref();
        entry.is_some_and(|entry| entry.caller.is_same(caller))
    }

    /// `#12`, or `api-srv #12`
    fn title(&self) -> String {
        let name = self.entry.as_ref().and_then(|entry| entry.name.as_ref());
        let name = name.map(|name| format!("{name} "));
        format!("{}#{}", name.unwrap_or_default(), self.run.number)
    }

    fn owner(&self) -> String {
        let entry = self.entry.as_ref();
        entry.map_or("an unknown session".to_owned(), |entry| {
            entry.caller.to_string()
        })
    }
}

pub struct Jobs {
    context: Context,
    state: PathBuf,
    host: Host,
}

impl Jobs {
    pub fn open(context: Context) -> Result<Self, Error> {
        let state = files::state()?;
        files::private_folder(&state.join("requests"))?;
        let words = context.words.join(" ");
        let node = context.node.clone();
        let host = Host::open(&state, "arc", move |hint| {
            format!("{words} {} {node}#{}{}", hint.verb, hint.run, hint.rest)
        })?;
        let jobs = Self {
            context,
            state,
            host,
        };
        jobs.sweep_if_due();
        Ok(jobs)
    }

    // ----- What is known -----

    fn entry_file(&self, request: &str) -> PathBuf {
        self.state.join("requests").join(format!("{request}.json"))
    }

    /// Where the script of a request is, if it has one.
    fn script_folder(&self, request: &str) -> PathBuf {
        self.state.join("scripts").join(request)
    }

    fn entry(&self, request: &str) -> Result<Option<Entry>, Error> {
        let is_valid = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if request.is_empty() || !request.chars().all(is_valid) {
            return Err(Error::usage("this is no ID of a request"));
        }
        files::load(&self.entry_file(request))
    }

    /// Every name with the request that has used it last.
    fn names(&self) -> Result<BTreeMap<String, String>, Error> {
        Ok(files::load(&self.state.join("names.json"))?.unwrap_or_default())
    }

    fn record(&self, number: u64) -> Option<Record> {
        let runs = self.state.join("jobs/main/runs");
        Record::load(&runs.join(format!("{number}.json")))
    }

    /// The request that a run belongs to. The supervisor writes it down before the
    /// command starts, so this holds whatever happens to the runner.
    fn request_of(&self, number: u64) -> Option<String> {
        let record = self.record(number)?;
        let tag = record.job.place.own_env.vars.get(TAG)?;
        Some(tag.shown().into_owned())
    }

    fn known(&self, run: Run) -> Known {
        let request = self.request_of(run.number);
        let entry = request.and_then(|request| self.entry(&request).ok().flatten());
        Known { run, entry }
    }

    /// Every run, the latest first.
    fn all(&self) -> impl Iterator<Item = Known> {
        let runs = self.host.runs().into_iter();
        runs.map(|run| self.known(run))
    }

    /// The run that a request has started, looking for it if nobody has written
    /// its number down.
    fn run_of(&self, entry: &Entry) -> Option<u64> {
        let is_it = |number: &u64| self.request_of(*number).as_ref() == Some(&entry.request);
        let runs = || self.host.runs().into_iter().map(|run| run.number);
        entry.run.or_else(|| runs().find(is_it))
    }

    fn find(&self, job: &Job) -> Result<Known, Error> {
        let node = &self.context.node;
        let missing = |message: String| Err(Error::new(ErrorCode::NotFound, message));
        let number = match job {
            Job::Number(number) => *number,
            Job::Name(name) => {
                let request = self.names()?.remove(name);
                let entry = request.and_then(|request| self.entry(&request).transpose());
                let entry = entry.transpose()?;
                match entry.and_then(|entry| self.run_of(&entry)) {
                    Some(number) => number,
                    None => return missing(format!("{node} has no job '{name}'")),
                }
            }
            Job::Request(request) => {
                let entry = self.entry(request)?;
                match entry.and_then(|entry| self.run_of(&entry)) {
                    Some(number) => number,
                    None => {
                        return missing(format!(
                            "{node} does not know this request, so the command was not started"
                        ));
                    }
                }
            }
        };
        let run = self.host.run(number).map_err(|_| {
            let latest = self.host.runs().first().map(|run| run.number);
            let latest = latest.map_or("there is none yet".to_owned(), |latest| {
                format!("the latest is #{latest}")
            });
            Error::new(
                ErrorCode::NotFound,
                format!("{node} has no job #{number}; {latest}"),
            )
        })?;
        Ok(self.known(run))
    }

    pub fn number(&self, job: &Job) -> Result<u64, Error> {
        Ok(self.find(job)?.run.number)
    }

    // ----- Start -----

    /// Starts a job and returns its number, or that of the job that this request
    /// has started before.
    pub fn start(&self, wanted: &request::Run) -> Result<u64, Error> {
        // From here to the end, no other request starts anything. One that comes
        // again waits, and then finds what the first one has done.
        let _lock = files::lock(&self.state.join("start.lock"), true)?;
        if let Some(entry) = self.entry(&wanted.request)? {
            return self.started_before(&entry);
        }
        let mut names = self.names()?;
        if let Some(name) = &wanted.name {
            self.check_name(name)?;
        }
        let dir = self.directory(wanted.dir.as_deref())?;
        let mut command = match &wanted.form {
            Form::Program(words) => {
                let words: Vec<_> = words.iter().map(|word| word.0.clone()).collect();
                Command::program(&dir, &words)
            }
            Form::Line(line) => Command::line(&dir, line),
            Form::Shell(text) => Command::shell(&dir, text),
            Form::Script(script) => {
                let folder = self.script_folder(&wanted.request);
                Command::program(&dir, &script.write(&folder)?)
            }
        };
        command.label = Some(self.context.node.clone());
        command.time_limit = wanted.time_limit_ms.map(Duration::from_millis);
        let env = wanted.env.iter();
        command.env = env
            .map(|(name, value)| (name.clone(), value.into()))
            .collect();
        command
            .env
            .push((TAG.to_owned(), wanted.request.clone().into()));

        checkpoint("before");
        // First of all, so that whoever comes later knows that it has begun.
        let mut entry = Entry {
            schema: 1,
            request: wanted.request.clone(),
            caller: self.context.caller.clone(),
            name: wanted.name.clone(),
            version: VERSION.to_owned(),
            run: None,
        };
        let file = self.entry_file(&entry.request);
        files::save(&file, &entry)?;
        checkpoint("registered");
        let run = self.host.start(command).inspect_err(|_| {
            // Nothing runs, and the same request may come again.
            let _ = fs::remove_file(&file);
            let _ = fs::remove_dir_all(self.script_folder(&wanted.request));
        })?;
        checkpoint("started");
        entry.run = Some(run.number);
        // The job runs, whatever goes wrong from here on.
        let _ = files::save(&file, &entry);
        if let Some(name) = &wanted.name {
            names.insert(name.clone(), entry.request);
            let _ = files::save(&self.state.join("names.json"), &names);
        }
        checkpoint("noted");
        Ok(run.number)
    }

    fn started_before(&self, entry: &Entry) -> Result<u64, Error> {
        let start = Instant::now();
        loop {
            if let Some(run) = self.run_of(entry) {
                return Ok(run);
            }
            // Its supervisor may be about to begin, so to start another one could
            // run the command twice.
            if start.elapsed() > PATIENCE {
                let message = "the runner was killed while it started this command, and there is \
                               no job of it; to run it, call arc again";
                return Err(Error::new(ErrorCode::NotFound, message));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn check_name(&self, name: &str) -> Result<(), Error> {
        let Ok(known) = self.find(&Job::Name(name.to_owned())) else {
            return Ok(());
        };
        if !known.run.is_running() {
            return Ok(());
        }
        let Context {
            node,
            words,
            caller,
            ..
        } = &self.context;
        let words = words.join(" ");
        let (whose, force) = match known.is_of(caller) {
            true => (String::new(), ""),
            false => (format!(", started by {}", known.owner()), " --force"),
        };
        let message = format!(
            "{name} still runs on {node} as #{}{whose}\nto stop it: {words} stop \
             {node}:{name}{force}",
            known.run.number
        );
        Err(Error::new(ErrorCode::Running, message))
    }

    fn directory(&self, given: Option<&str>) -> Result<PathBuf, Error> {
        let home = files::home()?;
        let workdir = files::expand(self.context.workdir.as_ref(), &home, &home);
        let dir = files::expand(given.unwrap_or_default().as_ref(), &home, &workdir);
        match dir.is_dir() {
            true => Ok(dir),
            false => {
                let shown = match given {
                    Some(given) if Path::new(given).is_relative() => {
                        format!("{given} (in {})", workdir.display())
                    }
                    _ => dir.display().to_string(),
                };
                Err(files::missing_directory(&dir, &shown))
            }
        }
    }

    // ----- Wait -----

    /// Waits for the end, or for so long, and shows how the job stands then.
    pub fn wait(
        &self,
        number: u64,
        limit: Option<Duration>,
        has_command: bool,
    ) -> Result<Answer, Error> {
        let run = self.host.wait(number, limit)?;
        self.show(run, None, has_command)
    }

    /// What a run has printed: all of it folded, or some of its lines.
    fn show(
        &self,
        run: Run,
        lines: Option<ash::embed::Lines>,
        has_command: bool,
    ) -> Result<Answer, Error> {
        let number = run.number;
        let max = self.context.max_chars;
        if self.context.is_json {
            return self.json(&run, lines);
        }
        let text = match lines {
            None => self.host.text(number, max.unwrap_or(DEFAULT_MAX_CHARS))?,
            Some(lines) => {
                let default = match lines {
                    ash::embed::Lines::Range(..) => RANGE_MAX_CHARS,
                    ash::embed::Lines::Last(_) => DEFAULT_MAX_CHARS,
                };
                self.host.lines(number, lines, max.unwrap_or(default))?
            }
        };
        Ok(Answer {
            text: match has_command {
                true => text,
                false => without_command(&text),
            },
            exit: exit_code(&run),
            ..Answer::default()
        })
    }

    fn json(&self, run: &Run, lines: Option<ash::embed::Lines>) -> Result<Answer, Error> {
        let number = run.number;
        let record = self.record(number);
        let record = record.ok_or_else(|| Error::io("the record of the job is gone"))?;
        let target = Target::new(&record.job, record.now());
        let max_chars = self.context.max_chars.unwrap_or(DEFAULT_MAX_CHARS);
        let config = ash::config::Config {
            max_chars,
            max_total_chars: usize::MAX,
            concurrency: 1,
            detach_after: None,
            timeout: None,
            fail_fast: false,
        };
        let failed = |error| Error::io(format!("cannot read the log of #{number}: {error}"));
        let targets = std::slice::from_ref(&target);
        let (data, is_truncated, next) = output::json(targets, &config, None).map_err(failed)?;
        let mut result = serde_json::to_value(&data.results[0]).expect("it is plain data");
        self.adapt(&mut result, number);
        if let Some(lines) = lines {
            let max = self.context.max_chars.unwrap_or(RANGE_MAX_CHARS);
            result["output"] = self.host.lines(number, lines, max)?.into();
        }
        Ok(Answer {
            exit: exit_code(run),
            data: result,
            is_truncated,
            next: next.map(|words| self.next(&words)),
            ..Answer::default()
        })
    }

    /// Puts what `arc` knows in the place of what only means something to `ash`.
    fn adapt(&self, result: &mut Value, number: u64) {
        let request = self.request_of(number);
        let entry = request
            .as_ref()
            .and_then(|request| self.entry(request).ok().flatten());
        let fields = result.as_object_mut().expect("it is an object");
        for name in ["slot", "log"] {
            fields.remove(name);
        }
        fields.insert("node".to_owned(), self.context.node.clone().into());
        fields.insert("request".to_owned(), request.into());
        fields.insert("job".to_owned(), entry.and_then(|entry| entry.name).into());
    }

    /// `ash log 12:22-240` as a command of `arc`.
    fn next(&self, words: &[String]) -> Vec<String> {
        let node = &self.context.node;
        let mut next = self.context.words.clone();
        let words =
            words.iter().skip(1).map(
                |word| match word.starts_with(|c: char| c.is_ascii_digit()) {
                    true => format!("{node}#{word}"),
                    false => word.clone(),
                },
            );
        next.extend(words);
        next
    }

    // ----- Log -----

    pub fn log(&self, wanted: &request::Log) -> Result<Answer, Error> {
        let known = self.find(&wanted.job)?;
        let lines = wanted.lines.map(lines);
        let answer = self.show(known.run, lines, true)?;
        // To read a log is a success, whatever the job was.
        Ok(Answer { exit: 0, ..answer })
    }

    /// Sends the log as it is.
    pub fn raw(
        &self,
        wanted: &request::Log,
        to: &mut impl std::io::Write,
    ) -> Result<Answer, Error> {
        let known = self.find(&wanted.job)?;
        self.host
            .raw(known.run.number, wanted.lines.map(lines), to)?;
        to.flush().map_err(|error| Error::io(error.to_string()))?;
        Ok(Answer::default())
    }

    // ----- Stop -----

    pub fn stop(&self, wanted: &request::Stop) -> Result<Answer, Error> {
        let caller = &self.context.caller;
        let node = &self.context.node;
        let known: Vec<Known> = match wanted.jobs.is_empty() {
            true => {
                let is_own = |known: &Known| known.run.is_running() && known.is_of(caller);
                self.all().filter(is_own).collect()
            }
            false => {
                let known = wanted.jobs.iter().map(|job| self.find(job));
                known.collect::<Result<_, _>>()?
            }
        };
        let is_foreign = |known: &&Known| known.run.is_running() && !known.is_of(caller);
        if let Some(foreign) = known.iter().find(is_foreign)
            && !wanted.is_forced
        {
            let message = format!(
                "{} belongs to {}, so nothing was stopped\nto stop it all the same: {} stop \
                 {node}#{} --force",
                foreign.title(),
                foreign.owner(),
                self.context.words.join(" "),
                foreign.run.number,
            );
            return Err(Error::new(ErrorCode::Owner, message));
        }
        let grace = Duration::from_millis(wanted.grace_ms);
        let stop = |known: &Known| self.host.stop(known.run.number, grace);
        let stopped: Vec<Result<Run, _>> = thread::scope(|scope| {
            let threads: Vec<_> = known
                .iter()
                .map(|known| scope.spawn(|| stop(known)))
                .collect();
            let results = threads.into_iter().map(|thread| thread.join());
            results.map(|result| result.expect("no panic")).collect()
        });
        let mut text = String::new();
        let mut data = Vec::new();
        for (known, run) in known.iter().zip(stopped) {
            let run = run?;
            let was_running = known.run.is_running();
            let title = known.title();
            let time = output::duration(run.duration_ms);
            text += &match (was_running, end(&run)) {
                (true, end) if end == "stopped" => {
                    format!("[{node}] stopped {title}, which ran for {time}\n")
                }
                (true, end) => format!("[{node}] {title} has ended: {end}\n"),
                (false, end) => format!("[{node}] {title} had already ended: {end}\n"),
            };
            data.push(json!({
                "node": node,
                "run": run.number,
                "job": known.entry.as_ref().and_then(|entry| entry.name.clone()),
                "status": run.status,
                "exit_code": run.exit_code,
                "was_running": was_running,
            }));
        }
        if text.is_empty() {
            text = format!("[{node}] nothing of this session runs\n");
        }
        Ok(Answer {
            text,
            data: data.into(),
            ..Answer::default()
        })
    }

    // ----- Status -----

    pub fn status(&self, wanted: &request::Status) -> Result<Answer, Error> {
        if let Some(job) = &wanted.job {
            return self.status_of(job);
        }
        let caller = &self.context.caller;
        let has_all = wanted.has_all_sessions;
        let known: Vec<Known> = self.all().collect();
        let (running, ended): (Vec<&Known>, Vec<&Known>) =
            known.iter().partition(|known| known.run.is_running());
        let is_shown = |known: &&&Known| has_all || known.is_of(caller);
        let others = running.iter().filter(|known| !known.is_of(caller)).count();
        let shown: Vec<&Known> = running.iter().filter(is_shown).copied().collect();
        let recent: Vec<&Known> = ended
            .iter()
            .filter(is_shown)
            .take(LISTED)
            .copied()
            .collect();
        let item = |known: &Known| {
            let time = output::duration(known.run.duration_ms);
            let command = ard::budget::elide_middle(&known.run.command, 80).replace('\n', " ");
            let end = match known.run.is_running() {
                true => format!("running {time}"),
                false => format!("{} ({time})", end(&known.run)),
            };
            let whose = match known.is_of(caller) {
                true => String::new(),
                false => format!(" ({})", known.owner()),
            };
            format!("{} {end}{whose} {command}", known.title())
        };
        let list = |name: &str, known: &[&Known]| {
            let items = known.iter().map(|known| item(known));
            let mut names = std::iter::once(name).chain(std::iter::repeat(""));
            let line = |item: String| format!("  {:<8}{item}\n", names.next().unwrap_or(""));
            items.map(line).collect::<String>()
        };
        let mut text = list("jobs:", &shown) + &list("recent:", &recent);
        if others > 0 && !has_all {
            text += &format!("  others: {others} running in other sessions\n");
        }
        let row = |known: &&Known| {
            json!({
                "run": known.run.number,
                "job": known.entry.as_ref().and_then(|entry| entry.name.clone()),
                "command": known.run.command,
                "dir": known.run.dir,
                "status": known.run.status,
                "exit_code": known.run.exit_code,
                "duration_ms": known.run.duration_ms,
                "session": known.entry.as_ref().map(|entry| entry.caller.session.clone()),
                "host": known.entry.as_ref().map(|entry| entry.caller.host.clone()),
            })
        };
        Ok(Answer {
            text,
            data: json!({
                "jobs": shown.iter().map(row).collect::<Vec<_>>(),
                "recent": recent.iter().map(row).collect::<Vec<_>>(),
                "running_in_other_sessions": others,
            }),
            ..Answer::default()
        })
    }

    fn status_of(&self, job: &Job) -> Result<Answer, Error> {
        let known = self.find(job)?;
        let run = &known.run;
        let record = self.record(run.number);
        let pid = record.as_ref().and_then(Record::pid);
        let target = record.map(|record| Target::new(&record.job, record.now()));
        let silent = target.as_ref().and_then(Target::silent_ms);
        let Context { node, words, .. } = &self.context;
        let words = words.join(" ");
        let time = output::duration(run.duration_ms);
        let mut text = format!("[{node}] {}: {} ({time})", known.title(), end(run));
        if let Some(pid) = pid {
            text += &format!(" pid {pid}");
        }
        if let Some(silent) = silent.filter(|silent| *silent >= 1000) {
            text += &format!(", no output for {}", output::duration(silent));
        }
        text += &format!(
            "\n  command: {}\n  dir:     {}\n  session: {}\n  log:     {words} log {node}#{}\n",
            run.command,
            run.dir,
            known.owner(),
            run.number
        );
        let data = json!({
            "node": node,
            "run": run.number,
            "job": known.entry.as_ref().and_then(|entry| entry.name.clone()),
            "command": run.command,
            "dir": run.dir,
            "status": run.status,
            "exit_code": run.exit_code,
            "signal": run.signal,
            "pid": pid,
            "duration_ms": run.duration_ms,
            "silent_ms": silent,
            "session": known.entry.as_ref().map(|entry| entry.caller.session.clone()),
            "host": known.entry.as_ref().map(|entry| entry.caller.host.clone()),
        });
        Ok(Answer {
            text,
            data,
            ..Answer::default()
        })
    }

    /// The names of jobs that run somewhere below a directory.
    pub fn running_in(&self, dir: &Path) -> Vec<String> {
        let is_there =
            |known: &Known| known.run.is_running() && Path::new(&known.run.dir).starts_with(dir);
        self.all()
            .filter(is_there)
            .map(|known| known.title())
            .collect()
    }

    // ----- What nobody needs any more -----

    /// Whether a build has jobs that it looks after.
    pub fn uses(&self, version: &str) -> bool {
        let is_it = |known: Known| {
            known.run.is_running() && known.entry.is_none_or(|entry| entry.version == version)
        };
        self.all().any(is_it)
    }

    fn sweep_if_due(&self) {
        let mark = self.state.join("swept");
        if files::age(&mark).is_some_and(|age| age < SWEEP_EVERY) {
            return;
        }
        let _ = files::save(&mark, &SystemTime::now());
        let entries = fs::read_dir(self.state.join("requests"));
        for entry in entries.into_iter().flatten().flatten() {
            let path = entry.path();
            if files::age(&path).is_none_or(|age| age < KEPT) {
                continue;
            }
            let known: Option<Entry> = files::load(&path).ok().flatten();
            let run = known.and_then(|entry| self.host.run(self.run_of(&entry)?).ok());
            if !run.is_some_and(|run| run.is_running()) {
                let _ = fs::remove_file(&path);
            }
        }
        let scripts = fs::read_dir(self.state.join("scripts"));
        for script in scripts.into_iter().flatten().flatten() {
            let request = script.file_name();
            let file = self.entry_file(&request.to_string_lossy());
            let is_old = files::age(&script.path()).is_some_and(|age| age > KEPT);
            if is_old && !file.exists() {
                let _ = fs::remove_dir_all(script.path());
            }
        }
        crate::deploy::delete_old(|version| self.uses(version));
    }
}

/// Where a test wants a runner to be killed: at the point that a file names. Only
/// in a build for tests.
pub fn checkpoint(name: &str) {
    if !cfg!(debug_assertions) {
        return;
    }
    let Ok(file) = files::state().map(|state| state.join("kill-at")) else {
        return;
    };
    if fs::read_to_string(&file).is_ok_and(|wanted| wanted == name) {
        // Only once.
        let _ = fs::remove_file(&file);
        // SAFETY: takes numbers only.
        unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    }
}

fn lines(lines: Lines) -> ash::embed::Lines {
    match lines {
        Lines::Range(start, end) => ash::embed::Lines::Range(start, end),
        Lines::Last(count) => ash::embed::Lines::Last(count),
    }
}

/// Whoever has just typed the command need not read it again.
fn without_command(text: &str) -> String {
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    if lines
        .get(1)
        .is_some_and(|line| line.starts_with("[arc] Command: "))
    {
        lines.remove(1);
    }
    lines.concat()
}

/// That of the command, or what stands for how it is.
fn exit_code(run: &Run) -> i32 {
    match run.exit_code {
        _ if run.is_running() => exit::RUNNING,
        Some(code) => code,
        None => exit::FAILURE,
    }
}

/// `exit=101`, or what took its place.
fn end(run: &Run) -> String {
    use ash::embed::Status;

    match (run.status, run.exit_code) {
        (Status::Exited, Some(code)) => format!("exit={code}"),
        (Status::Signaled, _) => format!("signal={}", run.signal.as_deref().unwrap_or("unknown")),
        (status, _) => {
            let name = serde_json::to_value(status).expect("it is a word");
            name.as_str().unwrap_or_default().replace('_', "-")
        }
    }
}
