//! What a conversation wrote, checked. Each log is traced by itself: what the
//! main agent has read, its subagents have not seen.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use agent_sessions::{Session, Source, discover, latest, map_sessions, map_sources};
use serde::{Deserialize, Serialize};

use crate::calls::{Answer, Gaps, Misfit, ask, wrote};
use crate::claim::{Claim, Class, Language, claims, language};
use crate::dated::Dated;
use crate::origin::{Origin, Traced, instructions, last_run, trace, written};
use crate::verify::{Installed, Verdict, declared_in};

#[derive(Clone, Serialize, Deserialize)]
pub struct Finding {
    #[serde(flatten)]
    pub traced: Traced,
    /// What came from memory, and any import that is not there: an error may be
    /// where the agent read its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Verdict>,
    /// Wrong at first, and gone from the file since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mended: bool,
    /// Nothing here can tell whether it was right, and no file says it any more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    /// Whether what is installed could tell anything about it.
    #[serde(skip)]
    pub decided: bool,
    /// The subagent that wrote it, where the main agent did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
}

/// What one log wrote: the main agent's, or that of a subagent.
#[derive(Serialize, Deserialize)]
pub struct Work {
    pub agent: String,
    pub id: String,
    pub conversation: String,
    pub helper: bool,
    pub at: Option<String>,
    /// When it last ran a program or a test without an error.
    ran: Option<String>,
    pub findings: Vec<Finding>,
    /// Everything it wrote, by file.
    pub wrote: BTreeMap<String, String>,
    #[serde(skip)]
    pub misfits: Vec<Misfit>,
    #[serde(skip)]
    pub dated: Vec<Dated>,
}

#[derive(Serialize)]
pub struct Report {
    pub agent: String,
    pub session: String,
    pub at: Option<String>,
    /// How many subagents wrote a part of it.
    #[serde(skip_serializing_if = "none")]
    pub subagents: usize,
    pub findings: Vec<Finding>,
    /// Calls that do not fit the installed package, still in the code.
    pub misfits: Vec<Misfit>,
    /// Written by heart and working, but deprecated by the installed package.
    pub dated: Vec<Dated>,
    /// Why nobody could tell whether a call fits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls_unchecked: Option<String>,
    /// Why nobody could tell whether something is deprecated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dated_unchecked: Option<String>,
    /// Why the addresses could not be opened, when that was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links_unchecked: Option<String>,
}

fn none(count: &usize) -> bool {
    *count == 0
}

/// The names a project declares itself. Finding them means reading all of its
/// code, so that waits until a session turns out to have written some.
pub fn own_names(repo: &Path) -> LazyLock<HashSet<String>, impl FnOnce() -> HashSet<String> + Send> {
    LazyLock::new(|| declared_in(repo))
}

/// What a session wrote into `repo`, unless that claims nothing.
pub fn work(session: &Session, repo: &Path, told: &[String], own: impl Fn(&str) -> bool) -> Option<Work> {
    let findings: Vec<Finding> = trace(session, repo, told, own).into_iter().map(|traced| Finding { traced, check: None, mended: false, gone: false, decided: false, subagent: None }).collect();
    if findings.is_empty() {
        return None;
    }
    Some(Work {
        agent: session.agent.clone(),
        id: session.id.clone(),
        conversation: session.conversation().to_owned(),
        helper: session.sidechain,
        at: session.events.iter().rev().find_map(|event| event.at.clone()),
        ran: last_run(session).and_then(|at| session.events[at].at.clone()),
        findings,
        wrote: written(session, repo),
        misfits: Vec::new(),
        dated: Vec::new(),
    })
}

/// What the files say now. Each is read once, however much was written to it.
struct Now<'a> {
    repo: &'a Path,
    /// `None` for a file that is not there.
    files: HashMap<String, Option<HashSet<Claim>>>,
}

impl<'a> Now<'a> {
    fn new(repo: &'a Path) -> Self {
        Self { repo, files: HashMap::new() }
    }

    fn claims(&mut self, file: &str) -> Option<&HashSet<Claim>> {
        let read = || std::fs::read_to_string(self.repo.join(file)).ok().map(|code| claims(file, &code).into_iter().collect());
        if !self.files.contains_key(file) {
            self.files.insert(file.to_owned(), read());
        }
        self.files.get(file)?.as_ref()
    }

    /// Whether the file still says what the agent once wrote there.
    fn holds(&mut self, item: &Traced) -> bool {
        self.claims(&item.file).is_some_and(|claims| claims.contains(&item.claim))
    }
}

/// Whether an installed package tells for sure what this import can name.
pub fn sure(item: &Traced) -> bool {
    match language(&item.file) {
        Some(Language::Script) => matches!(item.claim.class, Class::Symbol | Class::Entry),
        Some(Language::Rust | Language::Python) => item.claim.class == Class::Symbol,
        // A package is a part of a module, and that is asked for in go.mod.
        Some(Language::Go) => matches!(item.claim.class, Class::Symbol | Class::Package),
        _ => false,
    }
}

/// Checks one claim in every file it was written to. A mistake that still
/// stands somewhere counts, and only there.
fn judge(finding: &mut Finding, now: &mut Now, installed: &mut Installed, compiler: &Answer) {
    let heart = finding.traced.origin == Origin::Heart;
    let counts = heart || sure(&finding.traced);
    if !counts && finding.traced.claim.class != Class::Package {
        return;
    }
    let files = [finding.traced.file.clone()].into_iter().chain(finding.traced.also.clone());
    let items: Vec<Traced> = files.map(|file| Traced { file, also: Vec::new(), ..finding.traced.clone() }).collect();
    let checked: Vec<_> = items.iter().map(|item| (item, compiler.settle(item, installed.check(item)))).collect();
    finding.decided = checked.iter().any(|(_, check)| *check != Verdict::Open);
    // A package the agent has read about may be one it is about to install.
    if !counts {
        return;
    }
    let (wrong, right): (Vec<_>, Vec<_>) = checked.into_iter().partition(|(_, check)| matches!(check, Verdict::Missing(_)));
    let left: Vec<_> = wrong.iter().filter(|(item, _)| now.holds(item)).collect();
    if let [(first, check), rest @ ..] = left.as_slice() {
        finding.traced.also = rest.iter().map(|(item, _)| item.file.clone()).collect();
        finding.traced.file.clone_from(&first.file);
        finding.check = Some(check.clone());
    } else if heart {
        finding.mended = !wrong.is_empty();
        finding.check = wrong.into_iter().chain(right).next().map(|(_, check)| check);
        // A file that is not there may only have another name now.
        finding.gone = finding.check == Some(Verdict::Open) && !items.iter().any(|item| now.claims(&item.file).is_none() || now.holds(item));
    }
}

/// Checks everything in `works` against what is installed. Returns the files
/// that the compiler could not be asked about.
pub fn verify(works: &mut [Work], repo: &Path, own: &dyn Fn(&str) -> bool) -> Gaps {
    let mut installed = Installed::new(repo);
    let files: HashSet<&str> = works.iter().flat_map(|work| work.wrote.keys().map(String::as_str)).collect();
    let mut answer = ask(repo, &files, own, &mut installed);
    let mut others: Vec<&str> = files.into_iter().collect();
    others.sort_unstable();
    for file in others {
        answer.misfits.extend(installed.strangers(file));
        answer.misfits.extend(installed.misfits(file, &|_| true));
    }
    let mut now = Now::new(repo);
    for work in works {
        work.findings.iter_mut().for_each(|finding| judge(finding, &mut now, &mut installed, &answer));
        let own = |file: &str, line| work.wrote.get(file).is_some_and(|added| wrote(added, repo, file, line));
        // A name the agent saw in the project is the project's habit, not a memory.
        let heart = |name: &str| work.findings.iter().any(|finding| finding.traced.origin == Origin::Heart && finding.traced.claim.text == name);
        let misfits = answer.misfits.iter().filter(|misfit| own(&misfit.file, misfit.line)).cloned().collect();
        let mut dated: Vec<Dated> = answer.dated.iter().filter(|item| heart(&item.name) && own(&item.file, item.line)).cloned().collect();
        // The import and every use of a name are one thing to change.
        let mut seen = HashSet::new();
        dated.retain(|item| seen.insert((item.file.clone(), item.name.clone())));
        (work.misfits, work.dated) = (misfits, dated);
    }
    answer.gaps
}

/// Brings the logs of one conversation together. What a subagent wrote and the
/// main agent too, in the same file, counts once and as the main agent's.
pub fn join(session: String, mut works: Vec<Work>, gaps: &Gaps) -> Report {
    works.sort_by(|a, b| (a.helper, &a.at).cmp(&(b.helper, &b.at)));
    let mut out = Report {
        agent: works.first().map(|work| work.agent.clone()).unwrap_or_default(),
        session,
        at: works.iter().filter_map(|work| work.at.clone()).max(),
        subagents: works.iter().filter(|work| work.helper).count(),
        findings: Vec::new(),
        misfits: Vec::new(),
        dated: Vec::new(),
        calls_unchecked: None,
        dated_unchecked: None,
        links_unchecked: None,
    };
    let runs: Vec<Option<String>> = works.iter().map(|work| work.ran.clone()).collect();
    for work in works {
        let subagent = work.helper.then(|| work.id.clone());
        // What a subagent hands over is run by others after it has ended.
        let ran_later = work.helper && runs.iter().flatten().any(|ran| Some(ran) > work.at.as_ref());
        for mut finding in work.findings {
            finding.traced.ran |= ran_later;
            finding.subagent.clone_from(&subagent);
            add(&mut out.findings, finding);
        }
        for misfit in work.misfits {
            if !out.misfits.iter().any(|other| (&other.file, other.line, &other.name, &other.why) == (&misfit.file, misfit.line, &misfit.name, &misfit.why)) {
                out.misfits.push(Misfit { subagent: subagent.clone(), ..misfit });
            }
        }
        for item in work.dated {
            if !out.dated.iter().any(|other| (&other.file, &other.name) == (&item.file, &item.name)) {
                out.dated.push(Dated { subagent: subagent.clone(), ..item });
            }
        }
    }
    let heart = |finding: &Finding| finding.traced.origin == Origin::Heart;
    out.calls_unchecked = reasons(&out.findings, &gaps.calls, |finding| matches!(finding.traced.claim.class, Class::Package | Class::Entry | Class::Symbol));
    out.dated_unchecked = reasons(&out.findings, &gaps.dated, |finding| heart(finding) && matches!(finding.traced.claim.class, Class::Symbol | Class::Method));
    out
}

/// Why something that `concerns` takes could not be checked, each reason once.
fn reasons(findings: &[Finding], gaps: &BTreeMap<String, String>, concerns: impl Fn(&Finding) -> bool) -> Option<String> {
    let files = findings.iter().filter(|finding| concerns(finding)).flat_map(|finding| [&finding.traced.file].into_iter().chain(&finding.traced.also));
    let reasons: BTreeSet<&str> = files.filter_map(|file| gaps.get(file)).map(String::as_str).collect();
    (!reasons.is_empty()).then(|| Vec::from_iter(reasons).join("; "))
}

/// Adds a finding, or its files to the one that says the same already.
fn add(all: &mut Vec<Finding>, mut new: Finding) {
    let kind = |finding: &Finding| (std::mem::discriminant(&finding.traced.origin), finding.check.as_ref().map(std::mem::discriminant), finding.mended, finding.gone);
    let same = |finding: &Finding| finding.traced.claim == new.traced.claim && kind(finding) == kind(&new);
    // One mistake is one thing to correct, wherever each of them had it from.
    let missing = |finding: &Finding| !finding.mended && matches!(finding.check, Some(Verdict::Missing(_)));
    let says = |finding: &Finding| same(finding) || (finding.traced.claim == new.traced.claim && missing(finding) && missing(&new));
    let mut files = [new.traced.file.clone()].into_iter().chain(new.traced.also.clone()).collect::<Vec<_>>();
    files.retain(|file| !all.iter().filter(|finding| says(finding)).any(|finding| finding.traced.file == *file || finding.traced.also.contains(file)));
    if files.is_empty() {
        return;
    }
    if let Some(known) = all.iter_mut().find(|finding| finding.subagent.is_some() == new.subagent.is_some() && same(finding)) {
        known.traced.also.extend(files);
        known.traced.ran &= new.traced.ran;
        return;
    }
    new.traced.file = files.remove(0);
    new.traced.also = files;
    all.push(new);
}

/// Every log that wrote to `repo` and that `wanted` takes.
pub fn works(repo: &Path, told: &[String], own: &(impl Fn(&str) -> bool + Sync), wanted: impl Fn(&Session) -> bool + Sync) -> Vec<Work> {
    map_sessions(&[repo], |session| wanted(session).then(|| work(session, repo, told, own)).flatten()).0
}

/// The newest conversation that wrote to `repo`, each of its logs apart.
fn newest(repo: &Path, told: &[String], own: &(impl Fn(&str) -> bool + Sync)) -> Vec<Work> {
    let sources = discover(&[repo]);
    let Some(last) = latest(sources.clone(), &[repo], |session| work(session, repo, told, own).map(|work| (work.at.clone(), work))) else { return Vec::new() };
    // Claude Code names the files of a conversation, or their folder, after it.
    // Its older versions put the logs of all subagents beside them instead.
    let beside = |file: &Path| file.file_name().is_some_and(|name| name.to_string_lossy().starts_with("agent-")) && !file.components().any(|part| part.as_os_str() == "subagents");
    let kin = |source: &Source| source.agent != "claude" || source.file.to_string_lossy().contains(&last.conversation) || beside(&source.file);
    let sources: Vec<Source> = sources.into_iter().filter(kin).collect();
    map_sources(&sources, &[repo], |session| (session.conversation() == last.conversation).then(|| work(session, repo, told, own)).flatten()).0
}

/// The newest conversation, with its subagents: or the one whose id begins like
/// `only`, or all of them.
pub fn reports(repo: &Path, only: Option<&str>, all: bool) -> Vec<Report> {
    let own = own_names(repo);
    let own = |name: &str| own.contains(name);
    let is = |id: &str| only.is_none_or(|start| id.starts_with(start));
    let told = instructions(repo);
    let mut works = if only.is_none() && !all { newest(repo, &told, &own) } else { works(repo, &told, &own, |session| is(&session.id) || is(session.conversation())) };
    // A subagent that is asked for by its own id stands for itself.
    let group = |work: &Work| if is(&work.conversation) { work.conversation.clone() } else { work.id.clone() };
    if !all {
        let newest = works.iter().max_by(|a, b| a.at.cmp(&b.at)).map(group);
        works.retain(|work| Some(group(work)) == newest);
    }
    let gaps = verify(&mut works, repo, &own);
    let mut groups: BTreeMap<String, Vec<Work>> = BTreeMap::new();
    works.into_iter().for_each(|work| groups.entry(group(&work)).or_default().push(work));
    let mut out: Vec<Report> = groups.into_iter().map(|(session, works)| join(session, works, &gaps)).collect();
    out.sort_by(|a, b| b.at.cmp(&a.at));
    out
}

/// What there is instead of a report.
pub enum Nothing {
    /// Code was written, but it names nothing that could be looked up.
    Named,
    /// Why there is no code to look at.
    Written(String),
}

/// Looks again for what `reports` did not find anything in.
pub fn nothing(repo: &Path, only: Option<&str>) -> Nothing {
    let is = |id: &str| only.is_none_or(|start| id.starts_with(start));
    let codes = |session: &Session| written(session, repo).keys().any(|file| language(file).is_some());
    let (found, _) = map_sessions(&[repo], |session| (is(&session.id) || is(session.conversation())).then(|| codes(session)));
    match only {
        _ if found.contains(&true) => Nothing::Named,
        Some(id) if found.is_empty() => Nothing::Written(format!("no session here begins with {id}")),
        Some(id) => Nothing::Written(format!("session {id} wrote no code to {}", repo.display())),
        None => Nothing::Written(format!("no readable session wrote code to {}", repo.display())),
    }
}

pub fn wrong(findings: &[Finding]) -> impl Iterator<Item = (&Finding, &str)> {
    findings.iter().filter(|finding| !finding.mended).filter_map(|finding| match &finding.check {
        Some(Verdict::Missing(why)) => Some((finding, why.as_str())),
        _ => None,
    })
}

/// Whether nothing here can tell, and a person should look. A method may belong
/// to the language or to any value, so one that no package names is no sign of
/// trouble; such methods are only counted.
pub fn open(finding: &Finding) -> bool {
    finding.check == Some(Verdict::Open) && !finding.gone && finding.traced.claim.class != Class::Method
}

pub fn undecided(report: &Report) -> usize {
    report.findings.iter().filter(|finding| finding.check == Some(Verdict::Open) && !finding.gone && !open(finding)).count()
}

/// Whether there were packages and imports to look up, and not one of them
/// could be.
pub fn blind(reports: &[Report]) -> bool {
    let wanted = |finding: &&Finding| matches!(finding.traced.claim.class, Class::Package | Class::Entry | Class::Symbol);
    let mut imports = reports.iter().flat_map(|report| &report.findings).filter(wanted).peekable();
    imports.peek().is_some() && !imports.any(|finding| finding.decided)
}

/// Every file a claim stands in.
pub fn places(item: &Traced) -> String {
    [&item.file].into_iter().chain(&item.also).map(String::as_str).collect::<Vec<_>>().join(", ")
}

pub fn name(item: &Traced) -> String {
    let class = format!("{:?}", item.claim.class).to_lowercase();
    match &item.claim.of {
        Some(of) => format!("{class} {} ({of})", item.claim.text),
        None => format!("{class} {}", item.claim.text),
    }
}

/// Who wrote it, where that was not the main agent.
pub fn by(subagent: Option<&String>) -> &'static str {
    if subagent.is_some() { ", written by a subagent" } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claim::Claim;

    fn traced(claim: Claim, file: &str, origin: Origin) -> Traced {
        Traced { claim, file: file.into(), also: Vec::new(), origin, ran: false }
    }

    #[test]
    fn a_mistake_counts_wherever_it_still_stands() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join("node_modules/hono")).unwrap();
        std::fs::write(repo.path().join("node_modules/hono/index.d.ts"), "export declare class Hono {}").unwrap();
        let wrong = "import { getInfo } from 'hono';";
        std::fs::write(repo.path().join("a.ts"), "").unwrap();
        std::fs::write(repo.path().join("b.ts"), wrong).unwrap();
        let judged = |origin: Origin, also: &[&str]| {
            let traced = Traced { also: also.iter().map(ToString::to_string).collect(), ..traced(Claim::of(Class::Symbol, "getInfo", "hono"), "a.ts", origin) };
            let mut finding = Finding { traced, check: None, mended: false, gone: false, decided: false, subagent: None };
            judge(&mut finding, &mut Now::new(repo.path()), &mut Installed::new(repo.path()), &Answer::default());
            (matches!(finding.check, Some(Verdict::Missing(_))), finding.mended, places(&finding.traced))
        };
        let read = || Origin::Read { source: "$ npx tsc".into(), faded: false };
        assert_eq!(judged(Origin::Heart, &["b.ts"]), (true, false, "b.ts".into()), "fixed in one file, wrong in the other");
        assert_eq!(judged(Origin::Heart, &[]), (true, true, "a.ts".into()));
        assert_eq!(judged(read(), &["b.ts"]), (true, false, "b.ts".into()), "an error names it too");
        assert_eq!(judged(read(), &[]), (false, false, "a.ts".into()));
    }

    #[test]
    fn a_mistake_that_left_the_file_no_longer_stands() {
        let repo = tempfile::tempdir().unwrap();
        let item = traced(Claim::of(Class::Symbol, "eq", "orm/core"), "a.ts", Origin::Heart);
        assert!(!Now::new(repo.path()).holds(&item), "a deleted file claims nothing");
        std::fs::write(repo.path().join("a.ts"), "import { eq, table } from 'orm/core';").unwrap();
        assert!(Now::new(repo.path()).holds(&item));
        std::fs::write(repo.path().join("a.ts"), "import { eq } from 'orm';\nimport { table } from 'orm/core';").unwrap();
        assert!(!Now::new(repo.path()).holds(&item));
    }

    #[test]
    fn a_conversation_says_who_wrote_what() {
        let finding = |file: &str, origin: Origin| Finding { traced: traced(Claim::of(Class::Symbol, "start", "tiny"), file, origin), check: Some(Verdict::Open), mended: false, gone: false, decided: false, subagent: None };
        let work = |id: &str, helper: bool, at: &str, ran: Option<&str>, findings: Vec<Finding>| Work { agent: "x".into(), id: id.into(), conversation: "one".into(), helper, at: Some(at.into()), ran: ran.map(str::to_owned), findings, wrote: BTreeMap::new(), misfits: Vec::new(), dated: Vec::new() };
        let works = || vec![
            work("late", true, "4", None, vec![finding("c.ts", Origin::Heart)]),
            work("early", true, "2", None, vec![finding("a.ts", Origin::Heart), finding("b.ts", Origin::Heart)]),
            work("one", false, "5", Some("3"), vec![finding("a.ts", Origin::Heart), finding("b.ts", Origin::Told)]),
        ];
        let early = join("one".into(), works().split_off(1), &Gaps::default());
        assert!(early.findings.last().is_some_and(|finding| finding.subagent.is_some() && finding.traced.ran), "the main agent ran something after it had ended");
        let report = join("one".into(), works(), &Gaps::default());
        let rows: Vec<_> = report.findings.iter().map(|finding| (places(&finding.traced), finding.traced.origin.clone(), finding.subagent.as_deref(), finding.traced.ran)).collect();
        assert_eq!(rows, [
            ("a.ts".to_owned(), Origin::Heart, None, false),
            ("b.ts".to_owned(), Origin::Told, None, false),
            // It ran after the first subagent had ended, and not after the second.
            ("b.ts, c.ts".to_owned(), Origin::Heart, Some("early"), false),
        ]);
        assert_eq!((report.subagents, report.at.as_deref()), (2, Some("5")));
    }

    #[test]
    fn one_mistake_counts_once() {
        let wrong = |file: &str, origin: Origin, mended: bool, subagent: Option<&str>| Finding { traced: traced(Claim::of(Class::Symbol, "launch", "tiny"), file, origin), check: Some(Verdict::Missing("not exported by tiny".into())), mended, gone: false, decided: true, subagent: subagent.map(str::to_owned) };
        let read = || Origin::Read { source: "a.ts".into(), faded: false };
        let mut all = Vec::new();
        // The main agent had read what its subagent wrote by heart.
        for finding in [wrong("a.ts", read(), false, None), wrong("a.ts", Origin::Heart, false, Some("one")), wrong("b.ts", Origin::Heart, false, Some("one")), wrong("b.ts", read(), false, Some("two")), wrong("a.ts", Origin::Heart, true, Some("two"))] {
            add(&mut all, finding);
        }
        let rows: Vec<_> = all.iter().map(|finding| (finding.traced.file.as_str(), finding.subagent.as_deref(), finding.mended)).collect();
        assert_eq!(rows, [("a.ts", None, false), ("b.ts", Some("one"), false), ("a.ts", Some("two"), true)]);
    }

    #[test]
    fn a_reason_is_given_for_what_was_written() {
        let finding = |class, file: &str, origin: Origin| Finding { traced: traced(Claim::of(class, "start", "tiny"), file, origin), check: None, mended: false, gone: false, decided: false, subagent: None };
        let work = |findings: Vec<Finding>| Work { agent: "x".into(), id: "one".into(), conversation: "one".into(), helper: false, at: None, ran: None, findings, wrote: BTreeMap::new(), misfits: Vec::new(), dated: Vec::new() };
        let gaps = || {
            let files = |list: &[(&str, &str)]| list.iter().map(|(file, why)| (file.to_string(), why.to_string())).collect();
            Gaps { calls: files(&[("a.vue", "vue"), ("b.ts", "stopped")]), dated: files(&[("a.vue", "vue"), ("b.ts", "no node")]) }
        };
        let why = |findings: Vec<Finding>| {
            let report = join("one".into(), vec![work(findings)], &gaps());
            (report.calls_unchecked, report.dated_unchecked)
        };
        let both = vec![finding(Class::Symbol, "a.vue", Origin::Heart), finding(Class::Symbol, "b.ts", Origin::Heart), finding(Class::Method, "b.ts", Origin::Heart)];
        assert_eq!(why(both), (Some("stopped; vue".into()), Some("no node; vue".into())));
        assert_eq!(why(vec![finding(Class::Symbol, "b.ts", Origin::Told)]), (Some("stopped".into()), None), "a deprecated name counts only from memory");
        assert_eq!(why(vec![finding(Class::Method, "b.ts", Origin::Told), finding(Class::Symbol, "c.ts", Origin::Heart)]), (None, None));
    }
}
