//! Whether a call in Go code hands over as many arguments as the function takes,
//! and whether a value of a struct names fields that it has. Types are left to
//! the compiler.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::path::Path;

use super::paths::{Paths, Sight, Use, bodies};
use super::read::{Func, Shape};
use super::scan::{Kind as Token, Scan, exported};
use super::world::{Package, Spot};
use crate::answer::wide;
use crate::calls::{Unfit, like};

/// What stands between the marks of one kind, by its tokens. What is in brackets
/// stays together.
fn split(scan: &Scan, inside: Range<usize>, mark: u8) -> Vec<Range<usize>> {
    let (mut out, mut from, mut at) = (Vec::new(), inside.start, inside.start);
    while at < inside.end {
        match scan.kind(at) {
            Token::Mark(b'(' | b'[' | b'{') => at = scan.closing(at).unwrap_or(inside.end),
            Token::Mark(other) if other == mark => {
                out.push(from..at);
                from = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    // The last one may have a comma, too, and the end of the line behind it.
    if (from..inside.end).any(|at| scan.kind(at) != Token::End) {
        out.push(from..inside.end);
    }
    out
}

/// The parts between the commas of a list.
fn parts(scan: &Scan, inside: Range<usize>) -> Vec<Range<usize>> {
    split(scan, inside, b',')
}

/// `n arguments`
fn count(many: usize) -> String {
    if many == 1 { "1 argument".into() } else { format!("{many} arguments") }
}

struct Check<'a, 't> {
    paths: &'a Paths,
    scan: &'a Scan<'t>,
    bodies: OnceCell<HashSet<usize>>,
    wanted: &'a dyn Fn(usize) -> bool,
    out: Vec<Unfit>,
}

/// The calls and values on the lines that are `wanted` that do not fit what they
/// go to.
pub fn unfit(file: &Path, code: &str, paths: &Paths, wanted: &dyn Fn(usize) -> bool) -> Vec<Unfit> {
    let scan = Scan::of(code);
    let Some(sight) = Sight::of(&paths.within(file), &scan, paths.world.minor()) else { return Vec::new() };
    let packages = paths.packages(&sight);
    let mut check = Check { paths, scan: &scan, bodies: OnceCell::new(), wanted, out: Vec::new() };
    for one in &sight.uses {
        let Some(package) = packages.get(&one.local).and_then(|package| paths.whole(&package.path)) else { continue };
        let all = package.all(&one.name);
        if !exported(&one.name) || all.is_empty() {
            continue;
        }
        let funcs: Vec<&Func> = all.iter().filter_map(|spot| spot.item().func()).collect();
        if funcs.len() == all.len() {
            check.call(one, &funcs);
        } else if all.iter().all(|spot| spot.declared().is_some()) {
            check.conversion(one);
            check.value(one, &package, &all);
        }
    }
    check.out
}

impl Check<'_, '_> {
    fn call(&mut self, one: &Use, funcs: &[&Func]) {
        let scan = self.scan;
        let mut open = one.at + 1;
        if scan.is(open, b'[') {
            let Some(end) = scan.closing(open) else { return };
            open = end + 1;
        }
        let Some(end) = scan.closing(open).filter(|_| scan.is(open, b'(')) else { return };
        let given = parts(scan, open + 1..end);
        // One call may give all the arguments of another.
        if let [only] = given.as_slice()
            && scan.is(only.end - 1, b')')
        {
            return;
        }
        // `f(a, all...)` hands over what is in a list.
        let spread = (open..end).rev().find(|at| !matches!(scan.kind(*at), Token::End | Token::Mark(b','))).is_some_and(|at| scan.kind(at) == Token::Dots);
        let fits = |func: &&Func| {
            let (takes, rest) = (func.sign.takes.len(), func.sign.takes.last().is_some_and(|param| param.rest));
            if rest && !spread { given.len() + 1 >= takes } else { given.len() == takes }
        };
        // Another system may have it in another form.
        if funcs.iter().any(fits) || !(self.wanted)(one.line) {
            return;
        }
        let func = funcs[0];
        let takes = func.sign.takes.len();
        let rest = func.sign.takes.last().is_some_and(|param| param.rest);
        let what = match (takes, rest && !spread) {
            (0, _) => "no arguments".to_owned(),
            (_, true) => format!("at least {}", count(takes - 1)),
            _ => count(takes),
        };
        let name = format!("{}.{}", one.local, one.name);
        self.out.push(Unfit { line: one.line, why: format!("it takes {what}, and {} given: func {}{}{}", if given.len() == 1 { "1 is".to_owned() } else { format!("{} are", given.len()) }, one.name, func.generics, wide(&func.sign.text, 240)), name });
    }

    /// `http.HandlerFunc(serve)` makes one value a value of another type.
    fn conversion(&mut self, one: &Use) {
        let open = one.at + 1;
        let Some(end) = self.scan.closing(open).filter(|_| self.scan.is(open, b'(')) else { return };
        let given = parts(self.scan, open + 1..end).len();
        if given != 1 && (self.wanted)(one.line) {
            self.out.push(Unfit { line: one.line, name: format!("{}.{}", one.local, one.name), why: format!("it is a type, so it takes the one value to convert, and {given} are given") });
        }
    }

    fn value(&mut self, one: &Use, package: &std::rc::Rc<Package>, all: &[Spot]) {
        let scan = self.scan;
        let mut open = one.at + 1;
        if scan.is(open, b'[') {
            let Some(end) = scan.closing(open) else { return };
            open = end + 1;
        }
        if !scan.is(open, b'{') || self.bodies.get_or_init(|| bodies(scan)).contains(&open) {
            return;
        }
        let Some(end) = scan.closing(open) else { return };
        // `[]shop.Item{{Name: "a"}}` leaves the type of what is in it out.
        let mut before = one.at.checked_sub(3);
        let points = before.is_some_and(|at| scan.is(at, b'*'));
        if points {
            before = before.and_then(|at| at.checked_sub(1));
        }
        let many = before.is_some_and(|at| scan.is(at, b']'));
        if points && !many {
            return;
        }
        let mut values: Vec<Range<usize>> = Vec::new();
        if many {
            let Some(first) = (0..one.at).rev().find(|at| scan.is(*at, b'[') && scan.closing(*at) == before) else { return };
            // Of `[][]shop.Item{}` each part is a list.
            if first.checked_sub(1).is_some_and(|at| scan.is(at, b']') || scan.is(at, b'*')) {
                return;
            }
            for part in parts(scan, open + 1..end) {
                // The key of a map may be such a value itself.
                let from = split(scan, part.clone(), b':').get(1).map_or(part.start, |value| value.start);
                if scan.is(from, b'{')
                    && let Some(end) = scan.closing(from)
                {
                    values.push(from + 1..end);
                }
            }
        } else {
            values.push(open + 1..end);
        }
        let keys: Vec<usize> = values.into_iter().flat_map(|value| parts(scan, value)).map(|part| part.start).filter(|at| scan.kind(*at) == Token::Word && scan.is(at + 1, b':')).collect();
        if keys.is_empty() {
            return;
        }
        let Some((fields, methods)) = self.fields(all) else { return };
        for at in keys {
            let (name, line) = (scan.word(at), scan.tokens[at].line);
            if fields.contains(name) && exported(name) || !(self.wanted)(line) {
                continue;
            }
            let why = if fields.contains(name) {
                format!("`{name}` is not exported, so only {} itself can set it", package.path)
            } else if methods.contains(name) {
                format!("`{name}` is a method of it, not a field")
            } else {
                let public: BTreeSet<String> = fields.iter().filter(|name| exported(name)).cloned().collect();
                format!("it has no field `{name}`{}", like(&public, name, "has"))
            };
            self.out.push(Unfit { line, name: format!("{}.{}", one.local, one.name), why });
        }
    }

    /// The fields of a struct on every system, with those of what it embeds, and
    /// its methods. None when some of it is not known, or when it is no struct.
    fn fields(&self, all: &[Spot]) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
        let (mut fields, mut methods) = (BTreeSet::new(), BTreeSet::new());
        for spot in all {
            let mut at = spot.clone();
            for _ in 0..4 {
                let Shape::Named(name) = &at.declared()?.kind.shape else { break };
                at = self.paths.world.named(&at, name)?;
            }
            if !matches!(at.declared()?.kind.shape, Shape::Struct(_)) || !at.package.exact {
                return None;
            }
            let members = self.paths.world.members(spot);
            if !members.gaps.is_empty() {
                return None;
            }
            // What is hidden by a method of the same name is still a field below.
            members.all.into_iter().for_each(|member| { if member.method { &mut methods } else { &mut fields }.insert(member.name); });
        }
        Some((fields, methods))
    }
}
