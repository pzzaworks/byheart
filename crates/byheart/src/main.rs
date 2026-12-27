//! byheart: which parts of an agent's code it read, and which it remembered.

mod answer;
mod calls;
mod cargo;
mod changed;
mod claim;
mod comments;
mod dated;
mod declare;
mod exports;
mod fence;
mod fetch;
mod gate;
mod go;
mod guides;
mod library;
mod links;
mod look;
mod moved;
mod older;
mod origin;
mod own;
mod paths;
mod parts;
mod python;
mod report;
mod rust;
mod search;
mod show;
mod typed;
mod usage;
mod verify;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use agent_sessions::setup::{self, Host, Moment};
use agent_sessions::{Action, EventKind, Session, actions, helpers, hook, parse};
use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};

use calls::{Lines, Misfit};
use dated::Dated;
use origin::{Origin, Traced, instructions, relative, writes};
use claim::Class;
use report::{Finding, Nothing, Report, blind, by, name, nothing, open, own_names, places, reports, sure, undecided, verify, works, wrong};
use typed::typed;
use verify::{Installed, Verdict};

#[derive(Parser)]
#[command(version, about = "Gives coding agents the API of the packages you have installed in one answer, and checks what they wrote against them")]
struct Cli {
    /// The repository to look at: this folder by default, and for `gate` the one the session began in.
    #[arg(long, global = true)]
    repo: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Which {
    /// A session id, or its start. By default the newest conversation, with its subagents.
    #[arg(long)]
    session: Option<String>,
    /// Every session that wrote to this repository.
    #[arg(long, conflicts_with = "session")]
    all: bool,
    /// Open the addresses written by heart, too. Only this and `look --fetch` use the network.
    #[arg(long)]
    links: bool,
}

impl Which {
    fn reports(&self, repo: &Path) -> Vec<Report> {
        let mut found = reports(repo, self.session.as_deref(), self.all);
        if self.links
            && let Some(why) = links::check(repo, &mut found)
        {
            found.iter_mut().for_each(|report| report.links_unchecked = Some(why.clone()));
        }
        found
    }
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
    /// Fail when something written by heart is not in the installed code: 1 for a finding, 2 when nothing could be checked.
    Check {
        #[command(flatten)]
        which: Which,
    },
    /// Show what an installed npm package, a crate, a Python package or a Go package of the project declares, in one answer.
    #[command(after_help = "Exit code: 0 when a name or something that fits was found or none was asked, 1 when none was found, 2 when the package cannot be read.")]
    Look {
        /// A package or a crate, or an import path such as `msw/node`, `tokio::sync`, `rich.console` or `net/http`. `npm:name`, `crate:name`, `py:name` and `go:name` say which one is meant.
        package: String,
        /// Exports, their members as in `Queue.add`, `Runtime::block_on` or `Client.Do`, options, and types, or in quotes what you want to do, as in "retry a job". Without any, the exports are listed.
        names: Vec<String>,
        /// Read a package that is not installed: `name` or `name@version` is downloaded from npm, crates.io or PyPI into byheart's own cache. Nothing is installed, and nothing of it is run.
        #[arg(long)]
        fetch: bool,
    },
    /// Show what an upgrade of a package changes for the names that this project uses.
    #[command(after_help = "The older version is read from what npm, pnpm, bun, yarn, Cargo, uv, pip or Go still have on this machine. Exit code: 0 when all is declared as before, 1 when something changed, 2 when the versions cannot be compared.")]
    Changed {
        /// A package or a crate that is installed. `npm:name`, `crate:name`, `py:name` and `go:name` say which one is meant.
        package: String,
        /// The version to compare with. By default the one before, as the lock file or the `go.mod` in Git has it.
        #[arg(long)]
        from: Option<String>,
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
    /// A hook: after each tool call it names an import that is not there, and where it is. As a session starts it tells about `look`.
    Nudge {
        #[arg(long)]
        agent: String,
    },
    /// A stop hook, for an agent and its subagents: sends one back when its memory was wrong.
    Gate,
    /// Record a hook payload from stdin, for agents without a readable log.
    Hook {
        #[arg(long)]
        agent: String,
    },
}

/// The start of a session's id, as `--session` takes it. Only a random id is
/// told apart by its start; ids made from the time share theirs.
fn short(id: &str) -> &str {
    let random = id.len() == 36 && id.as_bytes()[14] == b'4' && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit());
    if random { &id[..8] } else { id }
}

fn main() -> anyhow::Result<ExitCode> {
    agent_sessions::allow_closed_pipe();
    let cli = Cli::parse();
    // A build that asks must not take a failure for a finding.
    let (checks, looks) = (matches!(cli.command, Command::Check { .. }), matches!(cli.command, Command::Look { .. } | Command::Changed { .. }));
    match run(cli) {
        Err(error) if checks => {
            eprintln!("the check failed: {error:#}");
            Ok(ExitCode::from(2))
        }
        Err(error) if looks => {
            eprintln!("{error:#}");
            Ok(ExitCode::from(2))
        }
        done => done,
    }
}

fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let mut payload = String::new();
    if matches!(cli.command, Command::Hook { .. } | Command::Nudge { .. } | Command::Gate) {
        std::io::stdin().read_to_string(&mut payload)?;
        if setup::is_second("byheart") {
            return Ok(ExitCode::SUCCESS);
        }
    }
    if let Command::Hook { agent } = &cli.command {
        agent_sessions::hook::capture(agent, &payload, &agent_sessions::hook::root())?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::Init { agents, remove } = &cli.command {
        setup::init("byheart", include_str!("skill.md"), agents, *remove, wishes)?;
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
            let found = which.reports(&repo);
            if found.is_empty() {
                bail!(match nothing(&repo, which.session.as_deref()) {
                    Nothing::Named => NAMELESS.to_owned(),
                    Nothing::Written(why) => why,
                });
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&found)?);
            } else if markdown {
                print!("{}", page(&found));
            } else {
                found.iter().for_each(print);
            }
        }
        Command::Check { which } => {
            return Ok(check(&repo, which.session.as_deref(), &which.reports(&repo)));
        }
        Command::Blame { file } => blame(&repo, &file)?,
        Command::Look { package, names, fetch: true } => return fetch::look(&repo, &package, &names),
        Command::Look { package, names, fetch: false } => return look::look(&repo, &package, &names),
        Command::Changed { package, from } => return look::changed(&repo, &package, from.as_deref()),
        // The agent's work goes on whatever happens here.
        Command::Gate => gate::gate(given.then_some(repo.as_path()), &payload).unwrap_or_else(|error| eprintln!("byheart: {error:#}")),
        Command::Hook { .. } | Command::Init { .. } | Command::Nudge { .. } => unreachable!("handled above"),
    }
    Ok(ExitCode::SUCCESS)
}

const NAMELESS: &str = "the code that was written names no package and no import";

/// Prints what is wrong. Finding nothing means something only when there was
/// something to look at.
fn check(repo: &Path, only: Option<&str>, reports: &[Report]) -> ExitCode {
    let mut clean = true;
    for (finding, why) in reports.iter().flat_map(|report| wrong(&report.findings)) {
        let item = &finding.traced;
        [&item.file].into_iter().chain(&item.also).for_each(|file| println!("{file}: {}: {why}{}", name(item), by(finding.subagent.as_ref())));
        clean = false;
    }
    for misfit in reports.iter().flat_map(|report| &report.misfits) {
        println!("{}:{}: {}: {}{}", misfit.file, misfit.line, misfit.name, misfit.why, by(misfit.subagent.as_ref()));
        clean = false;
    }
    for why in reports.iter().filter_map(|report| report.calls_unchecked.as_ref()).collect::<BTreeSet<_>>() {
        eprintln!("calls were not checked: {why}");
    }
    let links = reports.iter().find_map(|report| report.links_unchecked.as_ref());
    if let Some(why) = links {
        eprintln!("links were not checked: {why}");
    }
    if !clean {
        return ExitCode::FAILURE;
    }
    if links.is_some() {
        return ExitCode::from(2);
    }
    if reports.is_empty() {
        match nothing(repo, only) {
            Nothing::Named => {
                eprintln!("nothing to check: {NAMELESS}");
                return ExitCode::SUCCESS;
            }
            Nothing::Written(why) => eprintln!("nothing was checked: {why}"),
        }
    } else if blind(reports) {
        eprintln!("nothing was checked: no package or import could be looked up. Are the packages installed?");
    } else {
        return ExitCode::SUCCESS;
    }
    ExitCode::from(2)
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
    match reports.iter().map(|report| report.subagents).sum() {
        0 => {}
        1 => out.push_str("1 subagent wrote a part of it.\n"),
        many => out.push_str(&format!("{many} subagents wrote a part of it.\n")),
    }
    let mut table = |title: &str, rows: Vec<String>| {
        if !rows.is_empty() {
            out.push_str(&format!("\n**{title}**\n\n| What | Where | |\n| --- | --- | --- |\n{}", rows.concat()));
        }
    };
    let row = |(finding, why): (&Finding, &str)| format!("| `{}` | `{}` | {}{} |\n", cell(&name(&finding.traced)), cell(&places(&finding.traced)), cell(why), by(finding.subagent.as_ref()));
    let (dead, bad): (Vec<_>, Vec<_>) = reports.iter().flat_map(|report| wrong(&report.findings)).partition(|(finding, _)| finding.traced.claim.class == Class::Url);
    let mut bad: Vec<String> = bad.into_iter().map(row).collect();
    bad.extend(reports.iter().flat_map(|report| &report.misfits).map(|misfit| format!("| `{}` | `{}:{}` | {}{} |\n", cell(&misfit.name), cell(&misfit.file), misfit.line, cell(&misfit.why), by(misfit.subagent.as_ref()))));
    table("Does not match the installed packages", bad);
    table("Addresses that lead nowhere", dead.into_iter().map(row).collect());
    let old = reports.iter().flat_map(|report| &report.dated).map(|item| format!("| `{} ({})` | `{}:{}` | {} |\n", cell(&item.name), cell(&item.of), cell(&item.file), item.line, item.note.as_deref().unwrap_or_default().replace('|', "\\|")));
    table("Works, but the installed version has deprecated it", old.collect());
    let open = reports.iter().flat_map(|report| &report.findings).filter(|finding| open(finding) && !finding.traced.ran);
    table("Read these first: not confirmed, and nothing ran after they were written", open.map(|finding| format!("| `{}` | `{}` | |\n", cell(&name(&finding.traced)), cell(&finding.traced.file))).collect());
    let unchecked = |of: fn(&Report) -> Option<&String>| reports.iter().filter_map(of).collect::<BTreeSet<_>>();
    for why in unchecked(|report| report.calls_unchecked.as_ref()) {
        out.push_str(&format!("\nCalls were not checked: {why}.\n"));
    }
    for why in unchecked(|report| report.dated_unchecked.as_ref()) {
        out.push_str(&format!("\nDeprecated names were not checked: {why}.\n"));
    }
    for why in unchecked(|report| report.links_unchecked.as_ref()) {
        out.push_str(&format!("\nLinks were not checked: {why}.\n"));
    }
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
    println!("  {} claim{}: {read} read, {told} told, {heart} by heart", report.findings.len(), if report.findings.len() == 1 { "" } else { "s" });
    match report.subagents {
        0 => {}
        1 => println!("  1 subagent wrote a part of it"),
        many => println!("  {many} subagents wrote a part of it"),
    }
    let faded = count(|origin| matches!(origin, Origin::Read { faded: true, .. }));
    if faded > 0 {
        println!("  {faded} of the read ones were last seen before a compaction");
    }
    let section = |title: &str, heart: bool, mended: bool, pick: &dyn Fn(&Verdict) -> Option<String>| {
        let rows: Vec<String> = report
            .findings
            .iter()
            .filter(|finding| finding.mended == mended && (finding.traced.origin == Origin::Heart) == heart)
            .filter_map(|finding| Some((finding, pick(finding.check.as_ref()?)?)))
            .map(|(finding, detail)| format!("    {}  {}{detail}{}", name(&finding.traced), places(&finding.traced), by(finding.subagent.as_ref())))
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
    section("by heart, and wrong", true, false, &missing);
    section("read or told, and wrong all the same", false, false, &missing);
    if !report.misfits.is_empty() {
        println!("\n  called in a way the installed package does not take ({})", report.misfits.len());
        report.misfits.iter().for_each(|misfit| println!("    {}  {}:{}  {}{}", misfit.name, misfit.file, misfit.line, misfit.why, by(misfit.subagent.as_ref())));
    }
    section("by heart, wrong at first, fixed since", true, true, &missing);
    if !report.dated.is_empty() {
        println!("\n  by heart, and deprecated in the installed version ({})", report.dated.len());
        report.dated.iter().for_each(|item| println!("    {}", outdated(item)));
    }
    // What nobody looked up and nobody ran deserves your eyes first.
    let open = |ran: bool| move |finding: &Finding| open(finding) && finding.traced.ran == ran;
    for (title, wanted) in [("by heart, not confirmed, and nothing ran after it was written", open(false)), ("by heart, not confirmed, and something ran after it", open(true))] {
        let rows: Vec<&Finding> = report.findings.iter().filter(|finding| !finding.mended && wanted(finding)).collect();
        if !rows.is_empty() {
            println!("\n  {title} ({})", rows.len());
            rows.iter().for_each(|finding| println!("    {}  {}{}", name(&finding.traced), finding.traced.file, by(finding.subagent.as_ref())));
        }
    }
    // An address may open and still be of something else; its title tells.
    let opens: Vec<String> = report.findings.iter().filter(|finding| finding.traced.claim.class == Class::Url).filter_map(|finding| match &finding.check {
        Some(Verdict::Holds(title)) => Some(format!("    {}  {title}", finding.traced.claim.text)),
        _ => None,
    }).collect();
    if !opens.is_empty() {
        println!("\n  by heart, and opens: is it the page you mean? ({})", opens.len());
        opens.iter().for_each(|row| println!("{}", row.trim_end()));
    }
    let holds = report.findings.iter().filter(|finding| matches!(finding.check, Some(Verdict::Holds(_)))).count() - opens.len();
    if heart > opens.len() {
        println!("\n  by heart, and right: {holds}");
    }
    match undecided(report) {
        0 => {}
        count => println!("  by heart, not decided: {count} method{} (listed by --json)", if count == 1 { "" } else { "s" }),
    }
    if let Some(why) = &report.calls_unchecked {
        println!("  calls were not checked: {why}");
    }
    if let Some(why) = &report.dated_unchecked {
        println!("  deprecated names were not checked: {why}");
    }
    if let Some(why) = &report.links_unchecked {
        println!("  links were not checked: {why}");
    }
    println!();
}

/// Something deprecated on one line, with what the package says to use.
fn outdated(item: &Dated) -> String {
    let note = item.note.as_ref().map(|note| format!("  {note}")).unwrap_or_default();
    format!("{} ({})  {}:{}{note}{}", item.name, item.of, item.file, item.line, by(item.subagent.as_ref()))
}

fn blame(repo: &Path, file: &Path) -> anyhow::Result<()> {
    // As seen from here, or else from the repository that was asked for. This
    // folder may have a file of the same name.
    let found: Vec<PathBuf> = [file.to_path_buf(), repo.join(file)].iter().filter_map(|path| path.canonicalize().ok()).collect();
    let path = found.iter().find(|path| path.starts_with(repo)).or(found.first()).with_context(|| format!("cannot read {}", file.display()))?;
    let Ok(relative) = path.strip_prefix(repo) else { bail!("{} is outside {}", path.display(), repo.display()) };
    let relative = relative.to_string_lossy().into_owned();
    let code = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", file.display()))?;
    let own = own_names(repo);
    let own = |name: &str| own.contains(name);
    let mut works = works(repo, &instructions(repo), &own, |_| true);
    if works.is_empty()
        && let Nothing::Written(why) = nothing(repo, None)
    {
        bail!(why);
    }
    // Who wrote a claim here says where it came from, and the first of them.
    // Without one it came with the code from another file.
    works.sort_by(|a, b| a.at.cmp(&b.at));
    let placed = claim::placed(&relative, &code);
    let wanted: HashSet<&claim::Claim> = placed.iter().map(|(claim, _)| claim).collect();
    for work in &mut works {
        work.wrote.retain(|file, _| *file == relative);
        work.findings.retain(|finding| wanted.contains(&finding.traced.claim));
    }
    let mut claims: BTreeMap<claim::Claim, (bool, usize)> = BTreeMap::new();
    for (at, work) in works.iter().enumerate() {
        for Finding { traced, .. } in &work.findings {
            let here = traced.file == relative || traced.also.contains(&relative);
            let known = claims.entry(traced.claim.clone()).or_insert((here, at));
            if here && !known.0 {
                *known = (here, at);
            }
        }
    }
    for (at, work) in works.iter_mut().enumerate() {
        work.findings.retain(|finding| claims[&finding.traced.claim].1 == at);
        for finding in &mut work.findings {
            (finding.traced.file, finding.traced.also) = (relative.clone(), Vec::new());
        }
    }
    verify(&mut works, repo, &own);
    let claims: BTreeMap<&claim::Claim, &Finding> = works.iter().flat_map(|work| &work.findings).map(|finding| (&finding.traced.claim, finding)).collect();
    let color = std::io::stdout().is_terminal();
    for (at, line) in code.lines().enumerate() {
        let own = placed.iter().filter(|(_, line)| *line == at + 1).filter_map(|(claim, _)| claims.get(claim));
        let found = own.max_by_key(|finding| match (&finding.traced.origin, &finding.check) {
            (_, Some(Verdict::Missing(_))) => 3,
            (Origin::Heart, _) => 2,
            _ => 1,
        });
        let (mark, paint) = match found.map(|finding| (&finding.traced.origin, &finding.check)) {
            Some((Origin::Heart, Some(Verdict::Missing(why)))) => (format!("heart, {why}"), "31"),
            Some((Origin::Heart, Some(Verdict::Holds(place)))) => (format!("heart, in {place}"), "32"),
            Some((_, Some(Verdict::Missing(why)))) => (why.clone(), "31"),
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
    let run = format!("nudge --agent {}", host.id);
    let mut out: Vec<(Moment, String)> = [Moment::Start, Moment::Helper, Moment::After].map(|moment| (moment, run.clone())).into();
    if host.recorded {
        out.extend([Moment::Prompt, Moment::Failed].map(|moment| (moment, format!("hook --agent {}", host.id))));
    }
    // The gate reads the transcript, and these two are the ones it can read.
    if matches!(host.id, "claude" | "codex") {
        out.push((Moment::Stop, "gate".into()));
    }
    if host.id == "claude" {
        out.push((Moment::HelperStop, "gate".into()));
    }
    out
}

/// What a hook is told as a session or a subagent starts.
fn at_start(agent: &str, payload: &str) -> Option<String> {
    let payload: serde_json::Value = serde_json::from_str(payload).ok()?;
    let event = payload["hook_event_name"].as_str().unwrap_or_default().to_lowercase();
    // One agent does not name its events; only a start comes without a tool.
    let starts = matches!(event.as_str(), "sessionstart" | "subagentstart") || (event.is_empty() && agent == "copilot" && payload["toolName"].is_null());
    let folder = starts.then(|| payload["cwd"].as_str().or_else(|| payload["workspace_roots"][0].as_str()).unwrap_or("."))?;
    look::announcement(&Path::new(folder).canonicalize().ok()?).map(|text| agent_sessions::reply::reply(agent, &payload, &text))
}

/// So many names that are wrong for one reason get a line of their own.
const ALIKE: usize = 4;

/// Looks at what a tool call has just written. It speaks only of imports that
/// the installed package surely does not export: a package may still be about
/// to be installed, but a name that is not in it will not appear.
fn nudge(agent: &str, payload: &str) -> anyhow::Result<Option<String>> {
    if let Some(text) = at_start(agent, payload) {
        return Ok(Some(text));
    }
    if setup::host_of(agent).is_some_and(|host| host.recorded) {
        hook::capture(agent, payload, &hook::root())?;
    }
    let payload: serde_json::Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    let Some(session) = hook::moment(agent, &payload) else { return Ok(None) };
    let cwd = session.cwd.clone().unwrap_or_else(|| ".".into()).canonicalize()?;
    let (mut lines, mut calls) = (Vec::new(), Vec::new());
    let mut upgrades = None;
    for action in just_done(session, &payload, &cwd) {
        if let Action::Shell { command } = &action {
            let id = ["session_id", "conversation_id", "sessionId", "sessionID"].into_iter().find_map(|key| payload[key].as_str()).unwrap_or_default();
            upgrades = upgrades.or_else(|| moved::told(command, &cwd, id));
        }
        let Action::Write { path, added, removed } = action else { continue };
        let Some(folder) = cwd.join(&path).parent().filter(|folder| folder.is_dir()).map(Path::to_path_buf) else { continue };
        let repo = hook::project(&folder);
        // Without a `.git` the project is where the agent stands.
        let repo = if repo.join(".git").exists() || !folder.starts_with(&cwd) { repo } else { cwd.clone() };
        let Some(file) = relative(&repo, &cwd, &path) else { continue };
        let mut installed = Installed::new(&repo);
        // The file has the whole import, of which an edit may show one name.
        let code = std::fs::read_to_string(repo.join(&file)).unwrap_or_default();
        // An edit may only repeat a line, to say where it belongs.
        let (lines_now, put, gone): (Vec<&str>, _, _) = (code.lines().collect(), Lines::of(&added), Lines::of(&removed));
        let new = |line: usize| lines_now.get(line - 1).is_some_and(|line| put.has(line) && !gone.has(line));
        let owned: RefCell<HashMap<String, bool>> = RefCell::default();
        let mut seen = HashSet::new();
        // One wrong path may stand before many names.
        let mut same: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (claim, line) in claim::placed(&file, &code).into_iter().chain(claim::inline(&file, &code)) {
            let item = Traced { claim, file: file.clone(), also: Vec::new(), origin: Origin::Heart, ran: false };
            let path = if item.claim.class == claim::Class::Symbol { item.claim.of.as_deref() } else { Some(item.claim.text.as_str()) };
            let ours = || path.is_some_and(|path| *owned.borrow_mut().entry(path.to_owned()).or_insert_with(|| claim::language(&file).is_some_and(|language| own::owns(&repo, language, path, &file))));
            if !sure(&item) || seen.contains(&item.claim) || !new(line) || !seen.insert(item.claim.clone()) || ours() {
                continue;
            }
            if let Verdict::Missing(why) = installed.check(&item) {
                let known = same.entry(why.clone()).or_default();
                known.push(format!("`{}`", item.claim.text));
                if known.len() <= ALIKE {
                    lines.push(finding(&item, &why, None, &installed));
                }
            }
        }
        lines.extend(same.into_iter().filter(|(_, names)| names.len() > ALIKE).map(|(why, names)| format!("- {why}: so it is for {} too", names[ALIKE..].join(", "))));
        calls.extend(installed.misfits(&file, &new).iter().map(misfit));
    }
    let imports = (!lines.is_empty()).then(|| format!("These imports do not match the installed packages:\n{}", lines.join("\n")));
    let calls = (!calls.is_empty()).then(|| format!("These calls do not fit the installed packages:\n{}", calls.join("\n")));
    let text = [imports, calls, upgrades].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
    Ok((!text.is_empty()).then(|| agent_sessions::reply::reply(agent, &payload, &text)))
}

/// What the call in a payload did. Which lines a shell command wrote depends on
/// what the agent saw before it, so without its log nothing is said about them.
fn just_done(moment: Session, payload: &serde_json::Value, cwd: &Path) -> Vec<Action> {
    let EventKind::Call { name, input, .. } = &moment.events[0].kind else { return Vec::new() };
    let done = actions(name, input);
    if !done.iter().any(|action| matches!(action, Action::Shell { command } if typed(command, cwd).is_some())) {
        return writes(&moment, 0, cwd);
    }
    let Some(mut session) = log_of(payload) else { return done };
    // This very call may be in the log already.
    let now = session.events.iter().position(|event| matches!(&event.kind, EventKind::Call { id, .. } if payload["tool_use_id"] == id.as_str())).unwrap_or(session.events.len());
    session.events.truncate(now);
    session.events.extend(moment.events);
    writes(&session, now, cwd)
}

/// The log of the agent that a payload comes from, which may be a subagent.
fn log_of(payload: &serde_json::Value) -> Option<Session> {
    let main = PathBuf::from(payload["transcript_path"].as_str()?);
    let log = match payload["agent_id"].as_str() {
        Some(id) => helpers(&main).into_iter().find(|log| log.file_stem().is_some_and(|name| name.to_string_lossy() == format!("agent-{id}")))?,
        None => main,
    };
    parsed(&log).ok().filter(|session| session.events.iter().any(|event| matches!(event.kind, EventKind::Call { .. })))
}

/// The log of an agent whose hooks name one.
fn parsed(log: &Path) -> anyhow::Result<Session> {
    let codex = log.file_name().is_some_and(|name| name.to_string_lossy().starts_with("rollout-"));
    if codex { parse::codex(log) } else { parse::claude(log) }
}

/// A call that does not fit, on one line.
fn misfit(misfit: &Misfit) -> String {
    format!("- {} in {}:{}: {}{}", misfit.name, misfit.file, misfit.line, misfit.why, by(misfit.subagent.as_ref()))
}

/// One mistake on one line, with the way out when the package shows it.
fn finding(item: &Traced, why: &str, subagent: Option<&String>, installed: &Installed) -> String {
    let hint = installed.hint(item).map(|hint| format!(". {hint}")).unwrap_or_default();
    format!("- {} in {}: {why}{}{hint}", name(item), places(item), by(subagent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use claim::Claim;

    #[test]
    fn a_method_nobody_can_place_is_counted_not_listed() {
        let finding = |class, text: &str| {
            let traced = Traced { claim: Claim::of(class, text, "x"), file: "a.ts".into(), also: Vec::new(), origin: Origin::Heart, ran: false };
            Finding { traced, check: Some(Verdict::Open), mended: false, gone: false, decided: false, subagent: None }
        };
        let findings = vec![finding(Class::Method, "toEqual"), finding(Class::Method, "atan2"), finding(Class::Url, "https://api.example.com/v2")];
        let report = Report { agent: "x".into(), session: "0a1b2c3d-0000-4000-8000-000000000000".into(), at: None, subagents: 2, findings, misfits: Vec::new(), dated: vec![Dated { file: "a.ts".into(), line: 4, name: "email".into(), of: "zod".into(), note: Some("Use `z.email()` instead.".into()), subagent: None }], calls_unchecked: Some("TypeScript gave no answer".into()), dated_unchecked: Some("TypeScript was not found".into()), links_unchecked: None };
        assert_eq!(undecided(&report), 2);
        let page = page(&[report]);
        assert!(page.contains("api.example.com") && !page.contains("toEqual") && page.contains("3 of 3") && page.contains("2 methods could not be decided."), "{page}");
        assert!(page.contains("| `email (zod)` | `a.ts:4` | Use `z.email()` instead. |"), "{page}");
        assert!(page.contains("2 subagents wrote a part of it.") && page.contains("\nCalls were not checked: TypeScript gave no answer.\n\nDeprecated names were not checked: TypeScript was not found.\n"), "{page}");
        assert!(page.contains("From the log of session `0a1b2c3d`, by"), "{page}");
        for id in ["rollout-2026-01-01T00-00-00-0a1b2c3d", "20260101-100000-aaaa", "019b5a10-1111-7000-8000-000000000000", "0a1b2c3d-0000-4000-8000-000000000000/main"] {
            assert_eq!(short(id), id, "others may start like it");
        }
    }
}
