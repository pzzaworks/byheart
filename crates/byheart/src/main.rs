//! byheart: which parts of an agent's code it read, and which it remembered.

mod calls;
mod claim;
mod exports;
mod origin;
mod verify;

use std::collections::{BTreeMap, HashSet};
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use agent_sessions::setup::{self, Host, Moment};
use agent_sessions::{Action, EventKind, Session, actions, hook, map_sessions};
use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;

use calls::{Misfit, misfits, wrote};
use origin::{Origin, Traced, holds, instructions, relative, trace, written};
use verify::{Installed, Verdict, declared_in};

#[derive(Parser)]
#[command(version, about = "Tells code an agent looked up from code it wrote from memory")]
struct Cli {
    /// The repository to look at: this folder by default, and for `gate` the one the session began in.
    #[arg(long, global = true)]
    repo: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Which {
    /// A session id, or its start. The newest session by default.
    #[arg(long)]
    session: Option<String>,
    /// Every session that wrote to this repository.
    #[arg(long, conflicts_with = "session")]
    all: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Report what was written by heart and whether it holds.
    Audit {
        #[command(flatten)]
        which: Which,
        #[arg(long)]
        json: bool,
        /// Print Markdown, for a pull request.
        #[arg(long, conflicts_with = "json")]
        markdown: bool,
    },
    /// Show a file with the origin of every claim beside its line.
    Blame { file: PathBuf },
    /// Fail when something written by heart is not in the installed code.
    Check {
        #[command(flatten)]
        which: Which,
    },
    /// Set byheart up for the agents on this machine, through their own hooks.
    Init {
        /// Only these agents, for example `claude,codex`.
        #[arg(long = "agent", value_delimiter = ',')]
        agents: Vec<String>,
        /// Take it out again.
        #[arg(long)]
        remove: bool,
    },
    /// A hook after each tool call: names an import that is not there, and where it is.
    Nudge {
        #[arg(long)]
        agent: String,
    },
    /// A stop hook: sends the agent back when its memory was wrong.
    Gate,
    /// Record a hook payload from stdin, for agents without a readable log.
    Hook {
        #[arg(long)]
        agent: String,
    },
}

#[derive(Serialize)]
struct Finding {
    #[serde(flatten)]
    traced: Traced,
    /// Only what came from memory is checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    check: Option<Verdict>,
    /// Wrong at first, and gone from the file since.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    mended: bool,
}

#[derive(Serialize)]
struct Report {
    agent: String,
    session: String,
    at: Option<String>,
    findings: Vec<Finding>,
    /// Calls that do not fit the installed package, still in the code.
    misfits: Vec<Misfit>,
    #[serde(skip)]
    wrote: BTreeMap<String, String>,
}

fn report(session: &Session, repo: &Path, told: &[String], own: &HashSet<String>) -> Option<Report> {
    let findings: Vec<Finding> = trace(session, repo, told, own).into_iter().map(|traced| Finding { traced, check: None, mended: false }).collect();
    let at = session.events.iter().rev().find_map(|event| event.at.clone());
    (!findings.is_empty()).then(|| Report { agent: session.agent.clone(), session: session.id.clone(), at, findings, misfits: Vec::new(), wrote: written(session, repo) })
}

/// Whether the file still says what the agent once wrote there.
fn standing(repo: &Path, item: &Traced) -> bool {
    std::fs::read_to_string(repo.join(&item.file)).is_ok_and(|code| claim::claims(&item.file, &code).contains(&item.claim))
}

fn verify(reports: &mut [Report], repo: &Path, own: &HashSet<String>) {
    let mut installed = Installed::new(repo);
    for finding in reports.iter_mut().flat_map(|report| &mut report.findings) {
        if finding.traced.origin == Origin::Heart {
            let check = installed.check(&finding.traced);
            finding.mended = matches!(check, Verdict::Missing(_)) && !standing(repo, &finding.traced);
            finding.check = Some(check);
        }
    }
    let files: HashSet<&str> = reports.iter().flat_map(|report| report.wrote.keys().map(String::as_str)).collect();
    let found = misfits(repo, &files, own, &mut installed);
    for report in reports.iter_mut() {
        report.misfits = found.iter().filter(|misfit| report.wrote.get(&misfit.file).is_some_and(|added| wrote(added, repo, misfit))).cloned().collect();
    }
}

fn reports(repo: &Path, which: &Which) -> anyhow::Result<Vec<Report>> {
    let (told, own) = (instructions(repo), declared_in(repo));
    let (mut found, _) = map_sessions(&[repo], |session| {
        let wanted = which.session.as_ref().is_none_or(|id| session.id.starts_with(id.as_str()));
        if wanted { report(session, repo, &told, &own) } else { None }
    });
    found.sort_by(|a, b| b.at.cmp(&a.at));
    if !which.all {
        found.truncate(1);
    }
    if found.is_empty() {
        bail!("no readable session wrote code to {}", repo.display());
    }
    verify(&mut found, repo, &own);
    Ok(found)
}

fn wrong(report: &Report) -> impl Iterator<Item = (&Traced, &str)> {
    report.findings.iter().filter(|finding| !finding.mended).filter_map(|finding| match &finding.check {
        Some(Verdict::Missing(why)) => Some((&finding.traced, why.as_str())),
        _ => None,
    })
}

/// Whether nothing here can tell, and a person should look. A method may belong
/// to the language or to any value, so one that no package names is no sign of
/// trouble; such methods are only counted.
fn open(finding: &Finding) -> bool {
    finding.check == Some(Verdict::Open) && finding.traced.claim.class != claim::Class::Method
}

fn undecided(report: &Report) -> usize {
    report.findings.iter().filter(|finding| finding.check == Some(Verdict::Open) && !open(finding)).count()
}

/// The start of a session's id, as `--session` takes it. Only a random id is
/// told apart by its start; ids made from the time share theirs.
fn short(id: &str) -> &str {
    let random = id.len() == 36 && id.as_bytes()[14] == b'4' && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit());
    if random { &id[..8] } else { id }
}

fn name(item: &Traced) -> String {
    let class = format!("{:?}", item.claim.class).to_lowercase();
    match &item.claim.of {
        Some(of) => format!("{class} {} ({of})", item.claim.text),
        None => format!("{class} {}", item.claim.text),
    }
}

fn main() -> anyhow::Result<ExitCode> {
    agent_sessions::allow_closed_pipe();
    let cli = Cli::parse();
    let mut payload = String::new();
    if matches!(cli.command, Command::Hook { .. } | Command::Nudge { .. } | Command::Gate) {
        std::io::stdin().read_to_string(&mut payload)?;
    }
    if let Command::Hook { agent } = &cli.command {
        agent_sessions::hook::capture(agent, &payload, &agent_sessions::hook::root())?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::Init { agents, remove } = &cli.command {
        setup::init("byheart", agents, *remove, wishes)?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::Nudge { agent } = &cli.command {
        // The agent's work goes on whatever happens here.
        match nudge(agent, &payload) {
            Ok(Some(answer)) => println!("{answer}"),
            Ok(None) => {}
            Err(error) => eprintln!("byheart: {error:#}"),
        }
        return Ok(ExitCode::SUCCESS);
    }
    let given = cli.repo.is_some();
    let repo = cli.repo.unwrap_or_else(|| ".".into());
    let repo = repo.canonicalize().with_context(|| format!("{} is not a folder", repo.display()))?;
    match cli.command {
        Command::Audit { which, json, markdown } => {
            let found = reports(&repo, &which)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&found)?);
            } else if markdown {
                print!("{}", page(&found));
            } else {
                found.iter().for_each(print);
            }
        }
        Command::Check { which } => {
            let found = reports(&repo, &which)?;
            let mut clean = true;
            for (item, why) in found.iter().flat_map(wrong) {
                println!("{}: {}: {why}", item.file, name(item));
                clean = false;
            }
            for misfit in found.iter().flat_map(|report| &report.misfits) {
                println!("{}:{}: {}: {}", misfit.file, misfit.line, misfit.name, misfit.why);
                clean = false;
            }
            return Ok(if clean { ExitCode::SUCCESS } else { ExitCode::FAILURE });
        }
        Command::Blame { file } => blame(&repo, &file)?,
        Command::Gate => gate(given.then_some(repo.as_path()), &payload)?,
        Command::Hook { .. } | Command::Init { .. } | Command::Nudge { .. } => unreachable!("handled above"),
    }
    Ok(ExitCode::SUCCESS)
}

/// The audit for the people who read the pull request.
fn page(reports: &[Report]) -> String {
    let cell = |text: &str| text.replace('|', "\\|").replace('`', "'");
    let count = |test: fn(&Origin) -> bool| reports.iter().flat_map(|report| &report.findings).filter(|finding| test(&finding.traced.origin)).count();
    let (heart, all) = (count(|origin| *origin == Origin::Heart), count(|_| true));
    let mut out = format!("### What the agent wrote from memory\n\n{heart} of {all} imports, methods and versions were not looked up.\n");
    match reports.iter().map(undecided).sum() {
        0 => {}
        1 => out.push_str("1 method could not be decided.\n"),
        many => out.push_str(&format!("{many} methods could not be decided.\n")),
    }
    let mut table = |title: &str, rows: Vec<String>| {
        if !rows.is_empty() {
            out.push_str(&format!("\n**{title}**\n\n| What | Where | |\n| --- | --- | --- |\n{}", rows.concat()));
        }
    };
    let mut bad: Vec<String> = reports.iter().flat_map(wrong).map(|(item, why)| format!("| `{}` | `{}` | {} |\n", cell(&name(item)), cell(&item.file), cell(why))).collect();
    bad.extend(reports.iter().flat_map(|report| &report.misfits).map(|misfit| format!("| `{}` | `{}:{}` | {} |\n", cell(&misfit.name), cell(&misfit.file), misfit.line, cell(&misfit.why))));
    table("Does not match the installed packages", bad);
    let open = reports.iter().flat_map(|report| &report.findings).filter(|finding| open(finding) && !finding.traced.ran);
    table("Read these first: not confirmed, and nothing ran after they were written", open.map(|finding| format!("| `{}` | `{}` | |\n", cell(&name(&finding.traced)), cell(&finding.traced.file))).collect());
    let sessions = match reports {
        [one] => format!("session `{}`", short(&one.session)),
        many => format!("{} sessions", many.len()),
    };
    out + &format!("\n<sub>From the log of {sessions}, by [Byheart](https://byheart.pzza.works)</sub>\n")
}

fn print(report: &Report) {
    let count = |test: fn(&Origin) -> bool| report.findings.iter().filter(|finding| test(&finding.traced.origin)).count();
    let heart = count(|origin| *origin == Origin::Heart);
    let read = count(|origin| matches!(origin, Origin::Read { .. }));
    let told = count(|origin| *origin == Origin::Told);
    println!("{} {}", report.agent, report.session);
    println!("  {} claims: {read} read, {told} told, {heart} by heart", report.findings.len());
    let faded = count(|origin| matches!(origin, Origin::Read { faded: true, .. }));
    if faded > 0 {
        println!("  {faded} of the read ones were last seen before a compaction");
    }
    let section = |title: &str, mended: bool, pick: &dyn Fn(&Verdict) -> Option<String>| {
        let rows: Vec<String> = report
            .findings
            .iter()
            .filter(|finding| finding.mended == mended)
            .filter_map(|finding| Some((finding, pick(finding.check.as_ref()?)?)))
            .map(|(finding, detail)| format!("    {}  {}{detail}", name(&finding.traced), finding.traced.file))
            .collect();
        if !rows.is_empty() {
            println!("\n  {title} ({})", rows.len());
            rows.iter().for_each(|row| println!("{row}"));
        }
    };
    let missing = |verdict: &Verdict| match verdict {
        Verdict::Missing(why) => Some(format!("  {why}")),
        _ => None,
    };
    section("by heart, and wrong", false, &missing);
    if !report.misfits.is_empty() {
        println!("\n  called in a way the installed package does not take ({})", report.misfits.len());
        report.misfits.iter().for_each(|misfit| println!("    {}  {}:{}  {}", misfit.name, misfit.file, misfit.line, misfit.why));
    }
    section("by heart, wrong at first, fixed since", true, &missing);
    // What nobody looked up and nobody ran deserves your eyes first.
    let open = |ran: bool| move |finding: &Finding| open(finding) && finding.traced.ran == ran;
    for (title, wanted) in [("by heart, not confirmed, and nothing ran after it was written", open(false)), ("by heart, not confirmed, and something ran after it", open(true))] {
        let rows: Vec<&Finding> = report.findings.iter().filter(|finding| !finding.mended && wanted(finding)).collect();
        if !rows.is_empty() {
            println!("\n  {title} ({})", rows.len());
            rows.iter().for_each(|finding| println!("    {}  {}", name(&finding.traced), finding.traced.file));
        }
    }
    let holds = report.findings.iter().filter(|finding| matches!(finding.check, Some(Verdict::Holds(_)))).count();
    println!("\n  by heart, and right: {holds}");
    match undecided(report) {
        0 => println!(),
        count => println!("  by heart, not decided: {count} method{} (listed by --json)\n", if count == 1 { "" } else { "s" }),
    }
}

fn blame(repo: &Path, file: &Path) -> anyhow::Result<()> {
    let path = file.canonicalize().with_context(|| format!("cannot read {}", file.display()))?;
    let relative = path.strip_prefix(repo).context("the file is outside the repository")?.to_string_lossy().into_owned();
    let code = std::fs::read_to_string(&path)?;
    let mut claims: BTreeMap<claim::Claim, Finding> = BTreeMap::new();
    for report in reports(repo, &Which { session: None, all: true })?.into_iter().rev() {
        for finding in report.findings {
            // Claims are traced at their first use, which may be another file.
            claims.entry(finding.traced.claim.clone()).or_insert(finding);
        }
    }
    let color = std::io::stdout().is_terminal();
    for line in code.lines() {
        let own: Vec<_> = claim::claims(&relative, line).into_iter().filter_map(|claim| claims.get(&claim)).collect();
        let found = own.iter().filter(|finding| holds(line, &finding.traced.claim.text)).max_by_key(|finding| match (&finding.traced.origin, &finding.check) {
            (_, Some(Verdict::Missing(_))) => 3,
            (Origin::Heart, _) => 2,
            _ => 1,
        });
        let (mark, paint) = match found.map(|finding| (&finding.traced.origin, &finding.check)) {
            Some((Origin::Heart, Some(Verdict::Missing(why)))) => (format!("heart, {why}"), "31"),
            Some((Origin::Heart, Some(Verdict::Holds(place)))) => (format!("heart, in {place}"), "32"),
            Some((Origin::Heart, _)) => ("heart".to_owned(), "33"),
            Some((Origin::Told, _)) => ("told".to_owned(), "36"),
            Some((Origin::Read { source, .. }, _)) => (source.clone(), "2"),
            None => (String::new(), "0"),
        };
        let mark: String = mark.chars().take(30).collect();
        if color { println!("\x1b[{paint}m{mark:<30}\x1b[0m | {line}") } else { println!("{mark:<30} | {line}") }
    }
    Ok(())
}

/// What to run in an agent, and when.
fn wishes(host: &Host) -> Vec<(Moment, String)> {
    let mut out = vec![(Moment::After, format!("nudge --agent {}", host.id))];
    if host.recorded {
        out.extend([Moment::Prompt, Moment::Failed].map(|moment| (moment, format!("hook --agent {}", host.id))));
    }
    // The gate reads the transcript, and these two are the ones it can read.
    if matches!(host.id, "claude" | "codex") {
        out.push((Moment::Stop, "gate".into()));
    }
    out
}

/// Looks at what a tool call has just written. It speaks only of imports that
/// the installed package surely does not export: a package may still be about
/// to be installed, but a name that is not in it will not appear.
fn nudge(agent: &str, payload: &str) -> anyhow::Result<Option<String>> {
    if setup::host_of(agent).is_some_and(|host| host.recorded) {
        hook::capture(agent, payload, &hook::root())?;
    }
    let payload: serde_json::Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    let Some(session) = hook::moment(agent, &payload) else { return Ok(None) };
    let EventKind::Call { name: tool, input, .. } = &session.events[0].kind else { return Ok(None) };
    let cwd = session.cwd.clone().unwrap_or_else(|| ".".into()).canonicalize()?;
    let mut lines = Vec::new();
    for action in actions(tool, input) {
        let Action::Write { path, added, .. } = action else { continue };
        let Some(folder) = cwd.join(&path).parent().filter(|folder| folder.is_dir()).map(Path::to_path_buf) else { continue };
        let repo = hook::project(&folder);
        // Without a `.git` the project is where the agent stands.
        let repo = if repo.join(".git").exists() || !folder.starts_with(&cwd) { repo } else { cwd.clone() };
        let Some(file) = relative(&repo, &cwd, &path) else { continue };
        let mut installed = Installed::new(&repo);
        for claim in claim::claims(&file, &added) {
            let item = Traced { claim, file: file.clone(), origin: Origin::Heart, ran: false };
            let sure = item.claim.class == claim::Class::Symbol && claim::language(&file) == Some(claim::Language::Script);
            if !sure || !standing(&repo, &item) {
                continue;
            }
            if let Verdict::Missing(why) = installed.check(&item) {
                lines.push(finding(&item, &why, &installed));
            }
        }
    }
    let text = (!lines.is_empty()).then(|| format!("These imports do not match the installed packages:\n{}", lines.join("\n")));
    Ok(text.map(|text| agent_sessions::reply::reply(agent, &payload, &text)))
}

/// One mistake on one line, with the way out when the package shows it.
fn finding(item: &Traced, why: &str, installed: &Installed) -> String {
    let hint = installed.hint(item).map(|hint| format!(". {hint}")).unwrap_or_default();
    format!("- {} in {}: {why}{hint}", name(item), item.file)
}

/// Reads a stop hook's payload and answers in the shape Claude Code expects.
fn gate(repo: Option<&Path>, payload: &str) -> anyhow::Result<()> {
    let payload: serde_json::Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    // Already sent back once: let the agent finish instead of looping.
    if payload["stop_hook_active"] == true {
        return Ok(());
    }
    let Some(file) = payload["transcript_path"].as_str().map(PathBuf::from) else { return Ok(()) };
    let codex = file.file_name().is_some_and(|name| name.to_string_lossy().starts_with("rollout-"));
    let session = if codex { agent_sessions::parse::codex(&file)? } else { agent_sessions::parse::claude(&file)? };
    // A hook runs wherever the agent last went, which may be a folder inside
    // the project. The session began in the project itself.
    let repo = repo.or(session.cwd.as_deref()).unwrap_or(Path::new(".")).canonicalize().context("the session's folder")?;
    let repo = repo.as_path();
    let own = declared_in(repo);
    let Some(report) = report(&session, repo, &instructions(repo), &own) else { return Ok(()) };
    let mut reports = [report];
    verify(&mut reports, repo, &own);
    let installed = Installed::new(repo);
    let mut lines: Vec<String> = wrong(&reports[0]).map(|(item, why)| finding(item, why, &installed)).collect();
    lines.extend(reports[0].misfits.iter().map(|misfit| format!("- {} in {}:{}: {}", misfit.name, misfit.file, misfit.line, misfit.why)));
    if !lines.is_empty() {
        let reason = format!("The installed packages disagree with what you wrote. Look each one up, then fix it:\n{}", lines.join("\n"));
        println!("{}", serde_json::json!({ "decision": "block", "reason": reason }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use claim::{Claim, Class};

    #[test]
    fn a_method_nobody_can_place_is_counted_not_listed() {
        let finding = |class, text: &str| {
            let traced = Traced { claim: Claim::of(class, text, "x"), file: "a.ts".into(), origin: Origin::Heart, ran: false };
            Finding { traced, check: Some(Verdict::Open), mended: false }
        };
        let findings = vec![finding(Class::Method, "toEqual"), finding(Class::Method, "atan2"), finding(Class::Url, "https://api.example.com/v2")];
        let report = Report { agent: "x".into(), session: "0a1b2c3d-0000-4000-8000-000000000000".into(), at: None, findings, misfits: Vec::new(), wrote: BTreeMap::new() };
        assert_eq!(undecided(&report), 2);
        let page = page(&[report]);
        assert!(page.contains("api.example.com") && !page.contains("toEqual") && page.contains("3 of 3") && page.contains("2 methods could not be decided."), "{page}");
        assert!(page.contains("From the log of session `0a1b2c3d`, by"), "{page}");
        for id in ["rollout-2026-01-01T00-00-00-0a1b2c3d", "20260101-100000-aaaa", "019b5a10-1111-7000-8000-000000000000", "0a1b2c3d-0000-4000-8000-000000000000/main"] {
            assert_eq!(short(id), id, "others may start like it");
        }
    }

    #[test]
    fn a_mistake_that_left_the_file_no_longer_stands() {
        let repo = tempfile::tempdir().unwrap();
        let item = Traced { claim: Claim::of(Class::Symbol, "eq", "orm/core"), file: "a.ts".into(), origin: Origin::Heart, ran: false };
        assert!(!standing(repo.path(), &item), "a deleted file claims nothing");
        std::fs::write(repo.path().join("a.ts"), "import { eq, table } from 'orm/core';").unwrap();
        assert!(standing(repo.path(), &item));
        std::fs::write(repo.path().join("a.ts"), "import { eq } from 'orm';\nimport { table } from 'orm/core';").unwrap();
        assert!(!standing(repo.path(), &item));
    }
}
