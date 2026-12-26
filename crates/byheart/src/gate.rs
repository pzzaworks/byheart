//! The stop hook. It sends an agent back when its memory was wrong: a subagent
//! at its own end, and the main agent for what is left when the turn is over.

use std::collections::{BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use agent_sessions::{EventKind, Session, helpers, hook, parse};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::calls::Gaps;
use crate::origin::{instructions, written};
use crate::report::{Work, by, join, own_names, verify, work, wrong};
use crate::verify::Installed;
use crate::{finding, outdated, parsed};

/// How much of the subagents' logs one stop reads. Each of them is read at its
/// own end; more is left only when Byheart came in the middle of a job.
const MOST: u64 = 32 << 20;
/// How long a note is kept after its log was last looked at.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What the gate remembers of a log. Reading one again, and starting the
/// project's compiler, takes seconds, and this runs after every answer.
#[derive(Default, Serialize, Deserialize)]
struct Note {
    /// How long the log was when it was read.
    size: u64,
    /// The files it wrote, and what they held when they were last checked.
    files: Vec<String>,
    code: u64,
    /// Whether nobody has to hear about that code any more.
    settled: bool,
    /// The deprecated names somebody has heard about, each with its file.
    told: BTreeSet<(String, String)>,
}

/// A log and its note. What a subagent wrote is kept below the note.
struct Known {
    file: PathBuf,
    note: Note,
    work: String,
}

impl Known {
    fn of(repo: &Path, log: &Path) -> Self {
        let mut hasher = DefaultHasher::new();
        (repo, log).hash(&mut hasher);
        let file = store().join(format!("{:016x}", hasher.finish()));
        let note = std::fs::File::open(&file).ok().and_then(|file| {
            let mut line = String::new();
            BufReader::new(file).read_line(&mut line).ok()?;
            serde_json::from_str(&line).ok()
        });
        Self { file, note: note.unwrap_or_default(), work: String::new() }
    }

    /// Whether the note still tells all that the log says. After a subagent
    /// ends, a few more records follow, but no more calls.
    fn covers(&self, log: &Path) -> bool {
        let Ok(mut file) = std::fs::File::open(log) else { return false };
        let size = file.metadata().map_or(0, |about| about.len());
        let (known, mut rest) = (self.note.size, Vec::new());
        if known == 0 || size < known || size - known > 1 << 20 {
            return false;
        }
        let read = file.seek(SeekFrom::Start(known)).and_then(|_| file.read_to_end(&mut rest));
        read.is_ok() && !rest.windows(10).any(|part| part == b"\"tool_use\"")
    }

    fn save(&self) -> anyhow::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.create(true).write(true).truncate(true);
        // It holds code, like the log it was taken from.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let text = format!("{}\n{}", serde_json::to_string(&self.note)?, self.work);
        let write = || options.open(&self.file)?.write_all(text.as_bytes());
        write().with_context(|| format!("cannot write {}", self.file.display()))
    }

    fn work(&self) -> Option<Work> {
        if !self.work.is_empty() {
            return serde_json::from_str(&self.work).ok();
        }
        serde_json::from_str(std::fs::read_to_string(&self.file).ok()?.split_once('\n')?.1).ok()
    }
}

fn store() -> PathBuf {
    hook::root().join("byheart-checked")
}

/// Forgets the logs that nobody has worked on for long.
fn sweep() {
    let old = |entry: &std::fs::DirEntry| entry.metadata().and_then(|about| about.modified()).is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age > KEPT));
    for entry in std::fs::read_dir(store()).into_iter().flatten().filter_map(Result::ok).filter(old) {
        // Another stop may have been first.
        let _ = std::fs::remove_file(entry.path());
    }
}

/// What files hold now, each read once.
struct Code<'a> {
    repo: &'a Path,
    known: HashMap<String, u64>,
}

impl Code<'_> {
    fn of(&mut self, files: &[String]) -> u64 {
        let mut all = DefaultHasher::new();
        for file in files {
            let code = *self.known.entry(file.clone()).or_insert_with(|| {
                let mut hasher = DefaultHasher::new();
                std::fs::read(self.repo.join(file)).ok().hash(&mut hasher);
                hasher.finish()
            });
            (file, code).hash(&mut all);
        }
        all.finish()
    }

    fn due(&mut self, log: &Known) -> bool {
        !log.note.files.is_empty() && (!log.note.settled || log.note.code != self.of(&log.note.files))
    }
}

/// The folder a conversation began in.
fn began(log: &Path) -> Option<PathBuf> {
    parse::records(log).ok()?.find_map(|record| record["cwd"].as_str().map(PathBuf::from))
}

/// The subagents of a conversation, each with its note. A log that has grown is
/// read again, the newest first.
fn subagents(log: &Path, repo: &Path, working: bool, read: &(impl Fn(&Session) -> Option<Work> + Sync)) -> Vec<Known> {
    let (known, mut new): (Vec<_>, Vec<_>) = helpers(log).into_iter().map(|log| (Known::of(repo, &log), log)).partition(|(known, log)| known.covers(log));
    let about = |log: &Path| std::fs::metadata(log).ok().map(|about| (about.modified().ok(), about.len()));
    new.sort_by_cached_key(|(_, log)| std::cmp::Reverse(about(log)));
    let mut left = MOST;
    let fits = new.iter().take_while(|(_, log)| {
        let size = about(log).map_or(0, |(_, size)| size);
        let first = left == MOST;
        left = left.saturating_sub(size);
        first || left > 0
    });
    let fits = fits.count();
    new.truncate(fits);
    let next = AtomicUsize::new(0);
    let one = || {
        let mut out = Vec::new();
        while let Some((known, log)) = new.get(next.fetch_add(1, Ordering::Relaxed)) {
            let size = about(log).map_or(0, |(_, size)| size);
            let Ok(session) = parsed(log) else { continue };
            // One that is still at work hears about it at its own end.
            let ended = session.events.last().is_none_or(|event| matches!(event.kind, EventKind::Agent(_) | EventKind::User(_)));
            if working && !ended {
                continue;
            }
            let files = written(&session, repo).into_keys().collect::<Vec<_>>();
            let work = if files.is_empty() { None } else { read(&session) };
            let note = Note { size, files, code: known.note.code, settled: known.note.settled, told: known.note.told.clone() };
            let known = Known { file: known.file.clone(), note, work: work.and_then(|work| serde_json::to_string(&work).ok()).unwrap_or_default() };
            // Without a note it is read once more the next time.
            let _ = known.save();
            out.push(known);
        }
        out
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(new.len());
    let read: Vec<Known> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..threads).map(|_| scope.spawn(one)).collect();
        all.into_iter().flat_map(|thread| thread.join().unwrap_or_default()).collect()
    });
    known.into_iter().map(|(known, _)| known).chain(read).collect()
}

/// Reads a stop hook's payload and answers in the shape Claude Code expects.
pub fn gate(given: Option<&Path>, payload: &str) -> anyhow::Result<()> {
    let payload: Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    // Already sent back once: let the agent finish instead of looping.
    if payload["stop_hook_active"] == true {
        return Ok(());
    }
    let path = |key: &str| payload[key].as_str().map(PathBuf::from);
    let (main, helper) = (path("transcript_path"), payload["hook_event_name"] == "SubagentStop");
    // The small agents that the program starts for itself may leave no log.
    let Some(log) = (if helper { path("agent_transcript_path").filter(|log| log.is_file()) } else { main.clone() }) else { return Ok(()) };
    let size = std::fs::metadata(&log).map_or(0, |about| about.len());
    let session = parsed(&log)?;
    // A hook runs wherever the agent last went, which may be a folder inside
    // the project. The conversation began in the project itself.
    let whole = main.filter(|_| helper).and_then(|main| began(&main)).filter(|folder| session.cwd.as_ref().is_none_or(|cwd| cwd.starts_with(folder)));
    let repo = given.or(whole.as_deref()).or(session.cwd.as_deref()).unwrap_or(Path::new(".")).canonicalize().context("the session's folder")?;
    let repo = repo.as_path();
    let own = own_names(repo);
    let own = |name: &str| own.contains(name);
    let told = std::sync::LazyLock::new(|| instructions(repo));
    let read = |session: &Session| work(session, repo, &told, own);

    std::fs::create_dir_all(store()).with_context(|| format!("cannot write {}", store().display()))?;
    let mut first = Known::of(repo, &log);
    if first.note.size == 0 {
        sweep();
    }
    (first.note.size, first.note.files) = (size, written(&session, repo).into_keys().collect());
    let mut code = Code { repo, known: HashMap::new() };
    let mut due: Vec<(Known, Work)> = Vec::new();
    if code.due(&first) {
        if let Some(work) = read(&session) {
            if helper {
                first.work = serde_json::to_string(&work)?;
            }
            due.push((first, work));
        } else {
            (first.note.settled, first.note.code) = (true, code.of(&first.note.files));
            first.save()?;
        }
    } else {
        first.save()?;
    }
    drop(session);
    if !helper {
        let working = payload["background_tasks"].as_array().is_some_and(|tasks| tasks.iter().any(|task| matches!(task["type"].as_str(), Some("subagent" | "workflow" | "teammate"))));
        let others = subagents(&log, repo, working, &read).into_iter().filter(|log| code.due(log));
        due.extend(others.filter_map(|log| log.work().map(|work| (log, work))));
    }
    if due.is_empty() {
        return Ok(());
    }
    let (mut logs, mut works): (Vec<Known>, Vec<Work>) = due.into_iter().unzip();
    verify(&mut works, repo, &own);
    for (log, work) in logs.iter_mut().zip(&mut works) {
        // Whoever keeps a deprecated name after hearing about it has a reason.
        work.dated.retain(|item| log.note.told.insert((item.file.clone(), item.name.clone())));
        log.note.code = code.of(&log.note.files);
        // What a subagent leaves wrong is the main agent's to correct.
        log.note.settled = !helper || (work.misfits.is_empty() && wrong(&work.findings).next().is_none());
        if helper {
            work.helper = false;
        }
    }
    if let Some(reason) = reason(works, repo) {
        println!("{}", json!({ "decision": "block", "reason": reason }));
    }
    logs.iter_mut().try_for_each(|log| {
        if log.work.is_empty() {
            log.work = std::fs::read_to_string(&log.file).ok().and_then(|text| Some(text.split_once('\n')?.1.to_owned())).unwrap_or_default();
        }
        log.save()
    })
}

/// What the agent has to correct, if anything.
fn reason(works: Vec<Work>, repo: &Path) -> Option<String> {
    let report = join(String::new(), works, &Gaps::default());
    let installed = Installed::new(repo);
    let mut lines: Vec<String> = wrong(&report.findings).map(|(item, why)| finding(&item.traced, why, item.subagent.as_ref(), &installed)).collect();
    lines.extend(report.misfits.iter().map(|misfit| format!("- {} in {}:{}: {}{}", misfit.name, misfit.file, misfit.line, misfit.why, by(misfit.subagent.as_ref()))));
    let old: Vec<String> = report.dated.iter().map(|item| format!("- {}", outdated(item))).collect();
    let part = |title: &str, lines: Vec<String>| (!lines.is_empty()).then(|| format!("{title}:\n{}", lines.join("\n")));
    let parts = [
        part("The installed packages disagree with what you wrote. Look each one up, then fix it", lines),
        part("These work, but the installed version has deprecated them. Use what it has now, or tell the user why not", old),
    ];
    let reason = parts.into_iter().flatten().collect::<Vec<_>>().join("\n\n");
    (!reason.is_empty()).then_some(reason)
}
