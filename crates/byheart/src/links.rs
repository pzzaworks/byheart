//! Opens the addresses that were written by heart. This is the one thing here
//! that uses the network, so it only happens when somebody asks for it.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, ToSocketAddrs};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use regex::Regex;

use crate::claim::Class;
use crate::origin::Origin;
use crate::report::{Finding, Report, open};
use crate::verify::Verdict;

/// What an address answered.
#[derive(Debug, Default, Clone)]
struct Answer {
    /// The status, or 0 when nobody answered.
    status: u16,
    kind: String,
    /// Where it led in the end.
    at: String,
    body: String,
    /// The name of the host leads nowhere.
    nameless: bool,
    /// It was not asked for, because it leads into this network.
    kept: bool,
}

/// Looks up every address in the reports that nobody read and that is still in
/// the code. Returns why that was not possible, if it was not.
pub fn check(repo: &Path, reports: &mut [Report]) -> Option<String> {
    let mut code: BTreeMap<String, String> = BTreeMap::new();
    let own = owners(repo);
    // The files that still hold the address, for each finding that has some.
    let mut holding = |finding: &Finding| -> Vec<String> {
        let traced = &finding.traced;
        if traced.claim.class != Class::Url || traced.origin != Origin::Heart || !open(finding) || !public(&traced.claim.text) {
            return Vec::new();
        }
        let files = [&traced.file].into_iter().chain(&traced.also).filter(|file| {
            let code = code.entry((*file).clone()).or_insert_with(|| std::fs::read_to_string(repo.join(file)).unwrap_or_default());
            whole(code, &traced.claim.text)
        });
        files.cloned().collect()
    };
    let wanted: Vec<(&mut Finding, Vec<String>)> = reports.iter_mut().flat_map(|report| &mut report.findings).map(|finding| { let files = holding(finding); (finding, files) }).filter(|(_, files)| !files.is_empty()).collect();
    let urls: BTreeSet<String> = wanted.iter().map(|(finding, _)| finding.traced.claim.text.clone()).collect();
    if urls.is_empty() {
        return None;
    }
    if Command::new("curl").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err() {
        return Some("curl is needed to open them".into());
    }
    let answers = ask(&urls);
    if answers.values().all(|answer| answer.status == 0 && !answer.kept) {
        return Some("no address answered".into());
    }
    // Some hosts have no pages at all: only programs talk to them, and they
    // answer 404 to everybody else.
    let roots = answers.iter().filter(|(_, answer)| matches!(answer.status, 404 | 410)).map(|(url, _)| root(url)).collect();
    let bare: BTreeSet<String> = ask(&roots).into_iter().filter(|(_, answer)| matches!(answer.status, 0 | 404 | 410)).map(|(url, _)| url).collect();
    for (finding, files) in wanted {
        let url = &finding.traced.claim.text;
        let Some(answer) = answers.get(url) else { continue };
        let check = if bare.contains(&root(url)) && answer.status != 0 && !(200..300).contains(&answer.status) { Verdict::Open } else { verdict(url, answer, &own) };
        // Only the files that still hold a wrong address have it to correct.
        if matches!(check, Verdict::Missing(_)) {
            finding.traced.file.clone_from(&files[0]);
            finding.traced.also = files[1..].to_vec();
        }
        finding.check = Some(check);
    }
    None
}

fn root(url: &str) -> String {
    url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/") + "/"
}

/// The accounts this project is pushed to, as in `github.com/someone`. What is
/// private there looks missing to everybody else.
fn owners(repo: &Path) -> BTreeSet<String> {
    static REMOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:://|@)(?:[^/@]+@)?([\w.-]+)[:/]([\w.-]+)/").expect("a valid pattern"));
    let run = Command::new("git").arg("-C").arg(repo).args(["config", "--get-regexp", r"^remote\..*\.url$"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let text = run.map(|run| String::from_utf8_lossy(&run.stdout).to_lowercase()).unwrap_or_default();
    REMOTE.captures_iter(&text).map(|hit| format!("{}/{}", &hit[1], &hit[2])).collect()
}

/// Whether an address can be opened by anyone and without doing anything: no
/// machine of this network, nothing with a key in it, no pattern for others.
fn public(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else { return false };
    let path = &rest[rest.find(['/', '?', '#']).unwrap_or(rest.len())..];
    let page = path.split('#').next().unwrap_or_default();
    let words = || page.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    let pattern = ["/:", "%s", "%d", "*", "...", "[", "YOUR"].iter().any(|mark| path.contains(mark)) || words().any(|word| word.len() > 2 && word.chars().all(|c| matches!(c, 'x' | 'X')));
    // Opening one of these does something, such as starting a build.
    let acts = |word: &str| ["webhook", "webhooks", "trigger", "logout", "unsubscribe", "key", "token", "secret"].contains(&word.to_lowercase().as_str());
    named(url) && !pattern && !page.contains('?') && !words().any(|word| acts(word) || secret(word)) && !UUID.is_match(page)
}

static UUID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").expect("a valid pattern"));

/// A long word of letters and digits: a key, or at least nothing one remembers.
fn secret(word: &str) -> bool {
    word.len() >= 20 && word.contains(|c: char| c.is_ascii_digit()) && word.contains(|c: char| c.is_alphabetic())
}

/// Whether the host has a name that everybody can look up and that shows pages
/// to people.
fn named(url: &str) -> bool {
    const OWN: [&str; 16] = ["local", "localhost", "internal", "intranet", "private", "lan", "home", "test", "example", "invalid", "corp", "svc", "arpa", "localdomain", "onion", "storage"];
    // Names that lead to the address written in them, or to this machine.
    const BACK: [&str; 6] = ["localtest.me", "lvh.me", "nip.io", "sslip.io", "xip.io", "ts.net"];
    let host = url.split('/').nth(2).unwrap_or_default().split(['?', '#']).next().unwrap_or_default().to_lowercase();
    let last = host.rsplit('.').next().unwrap_or_default();
    let name = host.contains('.') && !host.contains(['@', ':', '[', '*']) && last.len() > 1 && last.chars().all(|c| c.is_ascii_alphabetic());
    let program = host.split('.').any(|part| ["api", "hooks", "webhooks"].contains(&part)) || ["schemas.", "ns.", "xmlns."].iter().any(|start| host.starts_with(start));
    name && !program && !OWN.contains(&last) && !BACK.iter().any(|end| host == *end || host.ends_with(&format!(".{end}")))
}

/// Whether the code holds the address to its end, and not only what others
/// are made from: `"https://example.org/users/" + id`, or `BASE_URL`.
fn whole(code: &str, url: &str) -> bool {
    static BASE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)(?:\w*(?:base|endpoint|prefix|origin|host|server|root|api|namespace)[\w-]*["']?\s*(?::\s*[\w<>&' ]+)?\s*[:=]\s*|join\(\s*)["'`]$"#).expect("a valid pattern"));
    code.match_indices(url).any(|(at, _)| {
        let rest = code[at + url.len()..].trim_start_matches(['.', '/', ':']);
        let mut next = rest.chars();
        let ends = match next.next() {
            Some('"' | '\'' | '`') => {
                let after = next.as_str();
                // A quote that something hangs on is part of a word or of a longer text.
                let hangs = after.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '$' | '"' | '\''));
                let after = after.trim_start();
                !hangs && !after.starts_with(['+', '%', '"', '\'', '`']) && !after.starts_with(".format(") && !after.starts_with(".concat(")
            }
            Some(',') => next.next().is_none_or(|c| c.is_whitespace() || matches!(c, '"' | '\'')),
            Some(c) => c.is_whitespace() || matches!(c, ')' | '>' | '<' | ';' | ']' | '|' | '*'),
            None => true,
        };
        ends && !BASE.is_match(before(code, at))
    })
}

/// The end of what stands in front of a place, enough to see what it is for.
pub fn before(code: &str, at: usize) -> &str {
    let start = (at.saturating_sub(80)..=at).find(|start| code.is_char_boundary(*start)).unwrap_or(at);
    &code[start..at]
}

/// Asks for every address, a few at a time.
fn ask(urls: &BTreeSet<String>) -> BTreeMap<String, Answer> {
    const AT_ONCE: usize = 8;
    let urls: Vec<&String> = urls.iter().collect();
    let (next, out) = (AtomicUsize::new(0), Mutex::new(BTreeMap::new()));
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE.min(urls.len()) {
            scope.spawn(|| {
                while let Some(url) = urls.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let answer = follow(url);
                    if let Ok(mut out) = out.lock() {
                        out.insert((*url).clone(), answer);
                    }
                }
            });
        }
    });
    out.into_inner().unwrap_or_default()
}

/// Opens an address and goes where it leads. Every step is looked at first, so
/// that no site sends the request into this network.
fn follow(url: &str) -> Answer {
    const STEPS: usize = 6;
    let mut at = url.to_owned();
    for step in 0..STEPS {
        let inside = match lookup(&at) {
            Some(ips) if ips.iter().any(|ip| !outside(*ip)) => true,
            _ => !named(&at),
        };
        if inside {
            return Answer { kept: true, ..Answer::default() };
        }
        let (mut answer, next) = get(&at);
        // The second try is for a name server that was busy.
        if answer.nameless {
            answer.nameless = step == 0 && lookup(&at).is_none() && get(&at).0.nameless;
        }
        match next.filter(|next| (300..400).contains(&answer.status) && next.starts_with("http")) {
            Some(next) => at = next,
            None => return answer,
        }
    }
    Answer::default()
}

/// The machines behind the host of an address, or `None` when nobody knows it.
fn lookup(url: &str) -> Option<Vec<IpAddr>> {
    let host = url.split('/').nth(2)?.split(['?', '#']).next()?;
    Some((host, 443).to_socket_addrs().ok()?.map(|at| at.ip()).collect())
}

fn outside(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() || (ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64)),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => outside(IpAddr::V4(ip)),
            None => !(ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || ip.is_unique_local() || ip.is_unicast_link_local()),
        },
    }
}

/// One request, and where the answer sends the reader.
fn get(url: &str) -> (Answer, Option<String>) {
    const TAIL: &str = "\n%{http_code}\t%{redirect_url}\t%{content_type}";
    let limits = ["--max-time", "12", "--max-filesize", "8000000", "--proto", "=http,https"];
    // Some sites turn away what does not look like a browser at all.
    let agent = "Mozilla/5.0 (compatible; byheart; link check)";
    let run = Command::new("curl").args(["-q", "-s", "--compressed", "--globoff"]).args(limits).args(["-A", agent, "-w", TAIL, "--", url]).stdin(Stdio::null()).output();
    let Ok(run) = run else { return (Answer::default(), None) };
    let text = String::from_utf8_lossy(&run.stdout);
    let (body, tail) = text.rsplit_once('\n').unwrap_or(("", &text));
    let mut tail = tail.split('\t');
    let mut part = || tail.next().unwrap_or_default().to_owned();
    let status = part().parse().unwrap_or(0);
    // The answer began, but did not end in time: it says nothing sure.
    let status = if run.status.success() { status } else { 0 };
    let next = Some(part()).filter(|next| !next.is_empty());
    (Answer { status, at: url.to_owned(), kind: part(), body: body.to_owned(), nameless: run.status.code() == Some(6), kept: false }, next)
}

static TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<title[^>]*>(.*?)</title>").expect("a valid pattern"));
static WITHIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r##"(?i)\bhref=["']?#([^"'\s>]+)"##).expect("a valid pattern"));

/// `id="setup"`, `name='setup'` and, as a minifier leaves it, `id=setup`.
static NAMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\s(?:id|name)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#).expect("a valid pattern"));

/// `caf%C3%A9` as a page writes it.
fn decoded(part: &str) -> String {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = (bytes[at] == b'%').then(|| part.get(at + 1..at + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What the answer says about the address. Only what no reader can open is
/// missing; a site that wants a login, or no robots, says nothing.
fn verdict(url: &str, answer: &Answer, own: &BTreeSet<String>) -> Verdict {
    /// Where a page of somebody else may be hidden rather than gone.
    const SHARED: [&str; 5] = ["github.com", "gitlab.com", "bitbucket.org", "huggingface.co", "codeberg.org"];
    let host = url.split('/').nth(2).unwrap_or_default();
    if answer.nameless {
        return Verdict::Missing(format!("there is no {host}"));
    }
    match answer.status {
        404 | 410 if !answer.kind.contains("json") => {
            let owner = format!("{host}/{}", url.split(['/', '#']).nth(3).unwrap_or_default()).to_lowercase();
            return match SHARED.contains(&host) {
                true if own.contains(&owner) => Verdict::Open,
                true => Verdict::Missing(format!("answers {}: gone, or private", answer.status)),
                false => Verdict::Missing(format!("answers {}", answer.status)),
            };
        }
        200..=299 => {}
        _ => return Verdict::Open,
    }
    let title = title(&answer.body);
    if ["just a moment", "client challenge", "attention required", "access denied", "are you a robot"].iter().any(|wall| title.to_lowercase().starts_with(wall)) {
        return Verdict::Open;
    }
    if let Some((_, part)) = url.split_once('#').filter(|(_, part)| !part.is_empty() && !part.starts_with(":~:")) {
        let names: BTreeSet<&str> = NAMED.captures_iter(&answer.body).filter_map(|hit| hit.get(1).or(hit.get(2)).or(hit.get(3))).map(|name| name.as_str()).collect();
        let has = |part: &str| names.contains(part) || names.contains(decoded(part).as_str());
        if !has(part) {
            // A page that lists its own parts was not put together by a script.
            let listed = WITHIN.captures_iter(&answer.body).filter(|hit| has(&hit[1])).take(3).count();
            return if listed == 3 { Verdict::Missing(format!("the page has no part #{part}")) } else { Verdict::Open };
        }
    }
    let plain = |url: &str| url.split('#').next().unwrap_or_default().trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.").trim_end_matches('/').to_owned();
    let moved = if plain(url) == plain(&answer.at) { String::new() } else { format!("now at {}", answer.at) };
    Verdict::Holds([title, moved].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", "))
}

fn title(body: &str) -> String {
    const LONGEST: usize = 90;
    let raw = TITLE.captures(body).map(|hit| hit[1].split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let named = [("&quot;", "\""), ("&#39;", "'"), ("&#x27;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " "), ("&mdash;", "-"), ("&ndash;", "-"), ("&middot;", "-"), ("&amp;", "&")];
    // A title comes from outside: nothing in it may steer the terminal.
    let text: String = named.iter().fold(raw, |text, (name, sign)| text.replace(name, sign)).chars().filter(|c| !c.is_control()).collect();
    if text.chars().count() > LONGEST { text.chars().take(LONGEST).collect::<String>().trim_end().to_owned() + "..." } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(status: u16, body: &str) -> Answer {
        Answer { status, kind: "text/html".into(), at: "https://docs.example.org/a".into(), body: body.into(), nameless: false, kept: false }
    }

    fn says(url: &str, answer: &Answer) -> Verdict {
        verdict(url, answer, &BTreeSet::from(["github.com/me".to_owned()]))
    }

    #[test]
    fn only_what_anyone_can_open_is_asked_for() {
        for url in ["https://github.com/dickeyxxx/netrc-parser", "https://docs.example.org/a", "https://arxiv.org/abs/2310.10996", "https://a.example.org/b#part"] {
            assert!(public(url), "{url}");
        }
        for url in [
            "http://10.0.0.5/admin", "http://router.local/x", "https://user:pw@a.org/x", "https://a.org:8443/x", "https://a.org/x?token=1", "https://hooks.example.org/services/T0", "https://a.org/users/:id",
            "https://a.org/webhooks/1", "https://api.a.org/%s", "http://intranet/x", "https://a.org/YOUR_ID", "http://[::1]/x",
            "https://api.a.org/bot12:AAEb/logOut", "https://ping.a.org/0a1b2c3d-0000-4000-8000-000000000001", "https://a.org/trigger/x/with/key/k", "https://eth.a.org/v2/AbC123dEf456GhI789jKl", "http://auth.default.svc/x",
            "http://nas.home.arpa/x", "http://app.localtest.me/x", "http://10.0.0.7.nip.io/x", "http://schemas.a.org/2010/word", "http://ns.a.org/xap/1.0",
        ] {
            assert!(!public(url), "{url}");
        }
    }

    #[test]
    fn the_start_of_an_address_is_no_address() {
        let url = "https://a.org/users";
        for code in ["get(\"https://a.org/users\")", "<A href=\"https://a.org/users\"/>", "[\"https://a.org/users\", \"b\"]", "docs: 'https://a.org/users',", "// see https://a.org/users, or", "// see https://a.org/users.", "<a href='https://a.org/users/'>", "https://a.org/users"] {
            assert!(whole(code, url), "{code}");
        }
        for code in ["get(\"https://a.org/users/\" + id)", "get(`https://a.org/users/${id}`)", "f\"https://a.org/users/{id}\"", "\"https://a.org/users-old\"", "\"https://a.org/users\" % id",
            "\"https://a.org/users/\" \"list.html\"", "\"https://a.org/users/\"$ID", "urljoin(\"https://a.org/users/\", id)", "\"https://a.org/users\".concat(id)", "'https://a.org/users's'", "https://a.org/users,,12,00.html",
            "const API_BASE = \"https://a.org/users\";", "endpoint: 'https://a.org/users',"] {
            assert!(!whole(code, url), "{code}");
        }
    }

    #[test]
    fn an_answer_is_only_held_against_an_address_when_it_is_clear() {
        let url = "https://docs.example.org/a";
        assert_eq!(says(url, &page(200, "<title>Setup &amp; use\n | Docs</title>")), Verdict::Holds("Setup & use | Docs".into()));
        assert_eq!(says(url, &page(404, "")), Verdict::Missing("answers 404".into()));
        for status in [0, 401, 403, 405, 429, 500, 503] {
            assert_eq!(says(url, &page(status, "")), Verdict::Open, "{status}");
        }
        assert_eq!(says("https://github.com/you/tool", &page(404, "")), Verdict::Missing("answers 404: gone, or private".into()));
        assert_eq!(says("https://github.com/Me/tool", &page(404, "")), Verdict::Open, "one's own may be private");
        assert_eq!(says(url, &Answer { kind: "application/json".into(), ..page(404, "{}") }), Verdict::Open);
        assert_eq!(says(url, &page(200, "<title>Just a moment...</title>")), Verdict::Open);
        assert_eq!(says(url, &Answer { nameless: true, ..Answer::default() }), Verdict::Missing("there is no docs.example.org".into()));
        assert_eq!(says("http://www.docs.example.org/a/", &page(200, "")), Verdict::Holds(String::new()), "the same place");
        assert_eq!(says("https://docs.example.org/old", &page(200, "<title>A</title>")), Verdict::Holds("A, now at https://docs.example.org/a".into()));
        assert_eq!(title("<title>\u{1b}[2Jgone</title>"), "[2Jgone");
    }

    #[test]
    fn a_part_is_only_missed_on_a_page_that_names_its_parts() {
        let list = "<a href=\"#one\">1</a><a href=\"#two\">2</a><a href=\"#three\">3</a><h2 id=\"one\"></h2><h2 id='two'></h2><h2 id=\"three\"></h2>";
        let url = |part: &str| format!("https://docs.example.org/a#{part}");
        assert_eq!(says(&url("two"), &page(200, list)), Verdict::Holds(String::new()));
        assert_eq!(says(&url("four"), &page(200, list)), Verdict::Missing("the page has no part #four".into()));
        assert_eq!(says(&url("four"), &page(200, "<div id=\"root\"></div>")), Verdict::Open, "a script draws this page");
        let bare = "<a href=#one>1</a><a href=#two>2</a><a href=#three>3</a><h2 class=x id=one></h2><h2 id=two class=y></h2><h2 id=three></h2><h2 id=\"caf\u{e9}\"></h2>";
        assert_eq!(says(&url("two"), &page(200, bare)), Verdict::Holds(String::new()), "without quotes");
        assert_eq!(says(&url("caf%C3%A9"), &page(200, bare)), Verdict::Holds(String::new()));
        assert_eq!(says(&url("tw"), &page(200, bare)), Verdict::Missing("the page has no part #tw".into()));
        assert_eq!(says(&url("L12"), &page(200, "code")), Verdict::Open);
    }

    #[test]
    fn nothing_in_this_network_is_asked() {
        for ip in ["10.0.0.1", "127.0.0.1", "192.168.1.1", "172.16.0.9", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:10.0.0.1"] {
            assert!(!outside(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "100.128.0.1", "2606:4700::1111"] {
            assert!(outside(ip.parse().unwrap()), "{ip}");
        }
        assert_eq!(root("https://a.org/b/c#d"), "https://a.org/");
        assert_eq!(root("https://a.org"), "https://a.org/");
    }
}
