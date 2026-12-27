//! Whether a call in Python code names an argument that what it calls does not
//! take. It speaks only when every declaration that may be meant was read, and
//! none of them takes the name.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_parameter, walk_pattern, walk_stmt};
use ruff_python_ast::{ExceptHandler, Expr, ExprCall, ExprContext, Parameter, Pattern, PySourceType, Stmt};
use ruff_text_size::Ranged;

use super::paths::Paths;
use super::read::{Node, Role};
use super::world::{Spot, Target, World, absolute};
use crate::calls::{Unfit, like};

/// What a name in a file is bound to.
#[derive(Clone, PartialEq)]
enum Bound {
    /// `import module`, or `from module import name`.
    Import(String, Option<String>),
    /// What the call of this path gives.
    Made(Vec<String>),
    Other,
}

/// A call that names arguments, each with its line.
struct Call {
    path: Vec<String>,
    named: Vec<(String, usize)>,
    /// The scopes around it, the innermost last.
    scopes: Vec<usize>,
}

/// What a file binds and calls.
struct Sight<'t> {
    text: &'t str,
    lines: Vec<usize>,
    scopes: Vec<usize>,
    opened: usize,
    bound: HashMap<String, Vec<(usize, Bound)>>,
    /// The attributes that something is set on, by name.
    set: HashSet<String>,
    /// It takes all names of another module, which may be any.
    star: bool,
    /// So many blocks around this place know that a call may fail.
    wary: usize,
    calls: Vec<Call>,
}

/// `a.b.c`, and nothing else.
fn path(expr: &Expr) -> Option<Vec<String>> {
    match expr {
        Expr::Name(name) => Some(vec![name.id.to_string()]),
        Expr::Attribute(part) => {
            let mut out = path(&part.value)?;
            out.push(part.attr.to_string());
            Some(out)
        }
        _ => None,
    }
}

impl Sight<'_> {
    fn bind(&mut self, name: &str, to: Bound) {
        let scope = self.scopes.last().copied().unwrap_or_default();
        self.bound.entry(name.to_owned()).or_default().push((scope, to));
    }

    fn slice(&self, of: impl Ranged) -> &str {
        &self.text[of.range().start().to_usize()..of.range().end().to_usize()]
    }

    fn line(&self, of: impl Ranged) -> usize {
        self.lines.partition_point(|start| *start <= of.range().start().to_usize())
    }

    fn inside(&mut self, wary: bool, body: &[Stmt]) {
        self.wary += usize::from(wary);
        body.iter().for_each(|stmt| self.visit_stmt(stmt));
        self.wary -= usize::from(wary);
    }

    fn called(&mut self, call: &ExprCall) {
        let Some(path) = path(&call.func) else { return };
        // A test may put something else in the place of a name.
        if path.last().is_some_and(|last| matches!(last.as_str(), "setattr" | "delattr" | "patch" | "object" | "dict" | "multiple")) {
            let texts = call.arguments.args.iter().filter_map(|given| if let Expr::StringLiteral(text) = given { text.value.to_str().rsplit('.').next().map(str::to_owned) } else { None });
            self.set.extend(texts.collect::<Vec<_>>());
        }
        let words = &call.arguments.keywords;
        let told = |line: usize| self.text[self.lines[line - 1]..].lines().next().is_some_and(|line| line.contains("type: ignore") || line.contains("pyright: ignore"));
        if self.wary > 0 || words.is_empty() || words.iter().any(|word| word.arg.is_none() || told(self.line(word))) || told(self.line(call)) {
            return;
        }
        let named = words.iter().filter_map(|word| Some((word.arg.as_ref()?.to_string(), self.line(word)))).collect();
        self.calls.push(Call { path, named, scopes: self.scopes.clone() });
    }
}

/// Whether a condition asks which version of something is here.
fn asks(test: &str) -> bool {
    static ASKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)version|compat|hasattr|signature|support|\bhas_|_v?\d+\b|\bv\d|py(?:thon)?_?\d").expect("a valid pattern"));
    ASKS.is_match(test)
}

impl<'a> Visitor<'a> for Sight<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(def) => {
                self.bind(&def.name, Bound::Other);
                def.decorator_list.iter().for_each(|mark| self.visit_decorator(mark));
                def.returns.iter().for_each(|kind| self.visit_annotation(kind));
                // What an argument is by default is worked out outside, but may only name what is there.
                self.opened += 1;
                self.scopes.push(self.opened);
                self.visit_parameters(&def.parameters);
                self.visit_body(&def.body);
                self.scopes.pop();
            }
            Stmt::ClassDef(def) => {
                self.bind(&def.name, Bound::Other);
                def.decorator_list.iter().for_each(|mark| self.visit_decorator(mark));
                def.arguments.iter().for_each(|given| self.visit_arguments(given));
                self.opened += 1;
                self.scopes.push(self.opened);
                self.visit_body(&def.body);
                self.scopes.pop();
            }
            Stmt::Import(import) => for name in &import.names {
                let whole = name.name.as_str();
                let (own, module) = name.asname.as_ref().map_or_else(|| { let first = whole.split('.').next().unwrap_or(whole); (first, first) }, |own| (own.as_str(), whole));
                self.bind(own, Bound::Import(module.to_owned(), None));
            },
            Stmt::ImportFrom(import) => for name in &import.names {
                self.star |= name.name.as_str() == "*";
                let own = name.asname.as_ref().unwrap_or(&name.name);
                self.bind(own, match &import.module {
                    Some(module) if import.level == 0 => Bound::Import(module.to_string(), Some(name.name.to_string())),
                    _ => Bound::Other,
                });
            },
            Stmt::Assign(assign) => {
                self.visit_expr(&assign.value);
                match (&assign.targets[..], &*assign.value) {
                    ([Expr::Name(name)], Expr::Call(call)) => self.bind(&name.id, path(&call.func).map_or(Bound::Other, Bound::Made)),
                    _ => assign.targets.iter().for_each(|target| self.visit_expr(target)),
                }
            }
            Stmt::AnnAssign(assign) => {
                self.visit_annotation(&assign.annotation);
                assign.value.iter().for_each(|value| self.visit_expr(value));
                match (&*assign.target, assign.value.as_deref()) {
                    (Expr::Name(name), Some(Expr::Call(call))) => self.bind(&name.id, path(&call.func).map_or(Bound::Other, Bound::Made)),
                    _ => self.visit_expr(&assign.target),
                }
            }
            Stmt::Global(all) => all.names.iter().for_each(|name| self.everywhere(name)),
            Stmt::Nonlocal(all) => all.names.iter().for_each(|name| self.everywhere(name)),
            Stmt::If(choice) => {
                self.visit_expr(&choice.test);
                let wary = asks(self.slice(&*choice.test)) || choice.elif_else_clauses.iter().filter_map(|arm| arm.test.as_ref()).any(|test| asks(self.slice(test)));
                self.inside(wary, &choice.body);
                for arm in &choice.elif_else_clauses {
                    arm.test.iter().for_each(|test| self.visit_expr(test));
                    self.inside(wary, &arm.body);
                }
            }
            Stmt::Try(attempt) => {
                // Who catches a TypeError tries whether a call is taken.
                let wary = attempt.handlers.iter().any(|handler| {
                    let ExceptHandler::ExceptHandler(handler) = handler;
                    handler.type_.as_ref().is_none_or(|kind| self.slice(&**kind).contains("TypeError"))
                });
                self.inside(wary, &attempt.body);
                for ExceptHandler::ExceptHandler(handler) in &attempt.handlers {
                    handler.type_.iter().for_each(|kind| self.visit_expr(kind));
                    handler.name.iter().for_each(|name| self.bind(name, Bound::Other));
                    self.inside(wary, &handler.body);
                }
                self.inside(false, &attempt.orelse);
                self.inside(false, &attempt.finalbody);
            }
            Stmt::With(with) => {
                with.items.iter().for_each(|item| self.visit_with_item(item));
                let wary = with.items.iter().any(|item| matches!(&item.context_expr, Expr::Call(call) if path(&call.func).and_then(|path| path.last().cloned()).is_some_and(|last| last.to_lowercase().contains("raises") || last == "suppress")));
                self.inside(wary, &with.body);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(name) if name.ctx != ExprContext::Load => self.bind(&name.id, Bound::Other),
            Expr::Attribute(part) if part.ctx != ExprContext::Load => {
                self.set.insert(part.attr.to_string());
            }
            Expr::If(choice) if asks(self.slice(&*choice.test)) => {
                self.wary += 1;
                walk_expr(self, expr);
                self.wary -= 1;
                return;
            }
            Expr::Call(call) => self.called(call),
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn visit_parameter(&mut self, parameter: &'a Parameter) {
        self.bind(&parameter.name, Bound::Other);
        walk_parameter(self, parameter);
    }

    fn visit_pattern(&mut self, pattern: &'a Pattern) {
        let name = match pattern {
            Pattern::MatchAs(one) => one.name.as_ref(),
            Pattern::MatchStar(one) => one.name.as_ref(),
            Pattern::MatchMapping(one) => one.rest(),
            _ => None,
        };
        name.into_iter().for_each(|name| self.bind(name, Bound::Other));
        walk_pattern(self, pattern);
    }
}

impl Sight<'_> {
    /// A name that a function takes from outside may be set by it at any time.
    fn everywhere(&mut self, name: &str) {
        for scope in 0..=self.opened {
            self.bound.entry(name.to_owned()).or_default().push((scope, Bound::Other));
        }
        self.bind(name, Bound::Other);
    }

    /// The module that a path begins in, and the way from there.
    fn imported(&self, path: &[String], scopes: &[usize]) -> Option<(String, Vec<String>)> {
        let all = self.bound.get(&path[0])?;
        let (_, first) = all.first()?;
        let Bound::Import(module, name) = first else { return None };
        let same = all.iter().all(|(_, bound)| bound == first) && all.iter().any(|(scope, _)| scopes.contains(scope));
        let rest: Vec<String> = name.iter().chain(&path[1..]).cloned().collect();
        (same && !rest.is_empty() && !rest.iter().any(|part| self.set.contains(part))).then(|| (module.clone(), rest))
    }

    /// The same for a value that was made in this scope and nowhere else.
    fn made(&self, path: &[String], scopes: &[usize]) -> Option<(String, Vec<String>)> {
        let here = scopes.last()?;
        let mut own = self.bound.get(&path[0])?.iter().filter(|(scope, _)| scope == here);
        let (Some((_, Bound::Made(by))), None) = (own.next(), own.next()) else { return None };
        if path.len() < 2 || self.set.contains(&path[1]) {
            return None;
        }
        self.imported(by, scopes)
    }
}

/// The calls in a file that do not fit. `open` gives the packages that a module
/// is found in, when it is not one of the project, and `wanted` says which
/// lines matter.
pub fn unfit(code: &str, open: &dyn Fn(&str) -> Option<Rc<Paths>>, wanted: &dyn Fn(usize) -> bool) -> Vec<Unfit> {
    let parsed = ruff_python_parser::parse_unchecked_source(code, PySourceType::Python);
    if !parsed.errors().is_empty() {
        return Vec::new();
    }
    let lines = std::iter::once(0).chain(code.match_indices('\n').map(|(at, _)| at + 1)).collect();
    let mut sight = Sight { text: code, lines, scopes: vec![0], opened: 0, bound: HashMap::new(), set: HashSet::new(), star: false, wary: 0, calls: Vec::new() };
    sight.visit_body(&parsed.syntax().body);
    if sight.star {
        return Vec::new();
    }
    // What is called, by its module and its path, and what that takes.
    type Asked = (String, Vec<String>, Vec<String>);
    let mut known: HashMap<Asked, Option<BTreeSet<String>>> = HashMap::new();
    let mut out = Vec::new();
    for call in &sight.calls {
        let named: Vec<&(String, usize)> = call.named.iter().filter(|(_, line)| wanted(*line)).collect();
        if named.is_empty() {
            continue;
        }
        let (at, inside) = match (sight.imported(&call.path, &call.scopes), sight.made(&call.path, &call.scopes)) {
            (Some(at), _) => (at, Vec::new()),
            (None, Some(at)) => (at, call.path[1..].to_vec()),
            (None, None) => continue,
        };
        let takes = known.entry((at.0, at.1, inside)).or_insert_with_key(|(module, path, inside)| open(module)?.world().takes(module, path, inside));
        let Some(takes) = takes else { continue };
        for (name, line) in named.into_iter().filter(|(name, _)| !takes.contains(name)) {
            let own: BTreeSet<String> = takes.iter().filter(|name| !matches!(name.as_str(), "self" | "cls") && !name.starts_with('_')).cloned().collect();
            out.push(Unfit { line: *line, name: call.path.join("."), why: format!("it takes no argument `{name}`{}", like(&own, name, "takes")) });
        }
    }
    out
}

/// What a path may lead to.
#[derive(Clone, PartialEq)]
enum Place {
    Item(Spot),
    Module(String),
}

/// Why it cannot be said what a name is.
enum Blind {
    /// It is in compiled code, or where the search came from. The other side of
    /// a module may speak for that.
    Elsewhere,
    Unsure,
}

type Places = Result<Vec<Place>, Blind>;

/// The ways that are being followed, so that a circle comes to an end.
type Busy = Vec<(String, String)>;

impl World {
    /// The names of all arguments that something may take, when that is known
    /// for certain. `inside` leads on from what the call of a class gives.
    fn takes(&self, module: &str, path: &[String], inside: &[String]) -> Option<BTreeSet<String>> {
        let mut places = vec![Place::Module(module.to_owned())];
        for part in path {
            places = self.next(places, part, &mut Vec::new()).ok()?;
        }
        if !inside.is_empty() {
            // Only a class surely gives itself.
            for place in &places {
                let Place::Item(spot) = place else { return None };
                self.constructor(spot)?;
            }
            for part in inside {
                places = self.next(places, part, &mut Vec::new()).ok()?;
            }
        }
        let mut out = BTreeSet::new();
        for place in places {
            let Place::Item(spot) = place else { return None };
            out.extend(if spot.class().is_some() { self.constructor(&spot)? } else { self.parameters(&spot)? });
        }
        Some(out)
    }

    /// What a name leads to from here.
    fn next(&self, from: Vec<Place>, name: &str, busy: &mut Busy) -> Places {
        if let [Place::Module(module)] = &from[..] {
            return self.every(module, name, busy).and_then(|found| if found.is_empty() { Err(Blind::Unsure) } else { Ok(found) });
        }
        let mut out = Vec::new();
        for place in from {
            match place {
                Place::Item(spot) if spot.class().is_some() => out.extend(self.method(&spot, name).ok_or(Blind::Unsure)?.into_iter().map(Place::Item)),
                _ => return Err(Blind::Unsure),
            }
        }
        Ok(out)
    }

    /// All that a module may have under a name, in its stub and in its code,
    /// and in every branch.
    fn every(&self, module: &str, name: &str, busy: &mut Busy) -> Places {
        let key = (module.to_owned(), name.to_owned());
        if busy.contains(&key) {
            return Err(Blind::Elsewhere);
        }
        busy.push(key);
        let found = self.every_from(module, name, busy);
        busy.pop();
        found
    }

    fn every_from(&self, module: &str, name: &str, busy: &mut Busy) -> Places {
        let unit = self.unit(module).filter(|unit| !self.bare(unit)).ok_or(Blind::Unsure)?;
        if unit.sides.is_empty() && unit.compiled.is_some() {
            return Err(Blind::Elsewhere);
        }
        let below = || format!("{module}.{name}");
        let mut out: Vec<Place> = Vec::new();
        let mut blind = None;
        for side in 0..unit.sides.len() {
            match self.side(&unit.name, side, name, busy) {
                Ok(found) => {
                    // The code has the last word on what is there.
                    if found.is_empty() && !out.is_empty() {
                        return Err(Blind::Unsure);
                    }
                    found.into_iter().for_each(|place| if !out.contains(&place) { out.push(place) });
                }
                Err(Blind::Elsewhere) => blind = Some(Blind::Elsewhere),
                Err(Blind::Unsure) => return Err(Blind::Unsure),
            }
        }
        if let Some(blind) = blind.filter(|_| out.is_empty()) {
            return Err(blind);
        }
        let module = || !unit.dirs.is_empty() && self.unit(&below()).is_some();
        if out.is_empty() && module() {
            return Ok(vec![Place::Module(below())]);
        }
        // An import of the module puts it in the place of the name.
        if out.iter().any(|place| matches!(place, Place::Item(_))) && module() { Err(Blind::Unsure) } else { Ok(out) }
    }

    fn side(&self, unit: &str, side: usize, name: &str, busy: &mut Busy) -> Places {
        let unit = self.unit(unit).ok_or(Blind::Unsure)?;
        let module = &unit.sides[side];
        if !module.broken.is_empty() || !module.scope.gaps.is_empty() {
            return Err(Blind::Unsure);
        }
        let mut out = Vec::new();
        let own = || module.scope.items.iter().enumerate().filter(|(_, item)| item.name == name);
        for (at, item) in own() {
            if item.handed {
                return Err(Blind::Unsure);
            }
            match &item.node {
                Node::Function(_) | Node::Class(_) => out.push(Place::Item(Spot { unit: unit.clone(), side, path: vec![at] })),
                // Without the package it needs, a name is often nothing.
                Node::Value(value) if value.kind.is_none() && value.text.as_deref() == Some("None") => {}
                Node::Value(_) => return Err(Blind::Unsure),
                Node::Alias(path) => {
                    let mut parts = path.split('.');
                    let mut found = self.every(&unit.name, parts.next().unwrap_or_default(), busy)?;
                    for part in parts {
                        found = self.next(found, part, busy)?;
                    }
                    if found.is_empty() {
                        return Err(Blind::Unsure);
                    }
                    out.extend(found);
                }
                Node::Import { module: from, name: what } => {
                    let from = absolute(&unit, from);
                    let below = what.as_ref().map(|what| format!("{from}.{what}"));
                    match (what, below) {
                        (Some(what), Some(below)) if from == unit.name && what == name => out.push(self.unit(&below).map(|_| Place::Module(below)).ok_or(Blind::Unsure)?),
                        (Some(what), _) => {
                            let found = self.every(&from, what, busy)?;
                            if found.is_empty() {
                                return Err(Blind::Unsure);
                            }
                            out.extend(found);
                        }
                        _ => out.push(self.unit(&from).map(|_| Place::Module(from)).ok_or(Blind::Unsure)?),
                    }
                }
            }
        }
        for item in module.scope.items.iter().filter(|item| item.name == "*") {
            let Node::Import { module: from, .. } = &item.node else { continue };
            let from = absolute(&unit, from);
            // What is declared below it stays.
            if own().any(|(_, own)| own.plain() && own.line > item.line) || self.listed(&from).is_some_and(|(names, open)| !open && !names.contains(name)) {
                continue;
            }
            out.extend(self.every(&from, name, busy)?.into_iter().filter(|place| matches!(place, Place::Item(_))));
        }
        Ok(out)
    }

    /// The methods that a class may have under a name.
    fn method(&self, class: &Spot, name: &str) -> Option<Vec<Spot>> {
        if !self.settled(class) || self.class_gaps(class, name).iter().any(|gap| touches(gap)) {
            return None;
        }
        let found = self.line(class).owners.iter().find_map(|owner| self.own(owner, name).map_or(Some(None), |found| (!found.is_empty()).then_some(Some(found))))??;
        found.iter().all(|spot| !spot.item().handed && matches!(spot.item().node, Node::Function(_) | Node::Class(_))).then_some(found)
    }

    /// What a class declares itself under a name, in its stub and in its code.
    fn own(&self, class: &Spot, name: &str) -> Option<Vec<Spot>> {
        let twin = self.twin(class);
        if class.unit.sides.len() > 1 && twin.is_none() {
            return None;
        }
        let mut out = Vec::new();
        for spot in std::iter::once(class).chain(&twin) {
            if spot.class().is_some_and(|class| class.again.iter().any(|again| again == name)) {
                return None;
            }
            out.extend(spot.inner(name));
        }
        Some(out)
    }

    /// Whether nothing but its own code decides what a class is and how one is
    /// made: no metaclass, no other form of it, and all of its bases are known.
    fn settled(&self, class: &Spot) -> bool {
        let line = self.line(class);
        line.gaps.is_empty() && line.owners.iter().all(|owner| {
            let Some(own) = owner.class() else { return true };
            let model = pydantic(owner);
            let once = |base: &str| owner.module().scope.items.iter().filter(|item| Some(item.name.as_str()) == base.split('.').next()).count() < 2;
            let hooks = || std::iter::once(owner.clone()).chain(self.twin(owner)).any(|spot| !spot.inner("__init_subclass__").is_empty());
            own.keywords.iter().all(|(key, value)| key == "metaclass" && (model || value.rsplit('.').next() == Some("ABCMeta")))
                && self.others(owner).is_empty()
                && own.bases.iter().all(|base| base.name.as_deref().is_some_and(once))
                && (model || owner.unit.native || !hooks())
        })
    }

    /// The names that a function takes.
    fn parameters(&self, spot: &Spot) -> Option<BTreeSet<String>> {
        let defs = spot.defs();
        let open = |def: &super::read::Def| def.role == Role::Property || def.params.iter().any(|param| param.stars == "**") || !def.wraps.iter().all(|mark| self.keeps(spot, mark));
        if defs.is_empty() || spot.item().handed || defs.iter().any(open) {
            return None;
        }
        Some(defs.iter().flat_map(|def| &def.params).filter(|param| param.stars.is_empty()).map(|param| param.name.clone()).collect())
    }

    /// The package that a name in a file comes from, and `builtins` for one of
    /// Python itself.
    fn origin(&self, spot: &Spot, name: &str) -> Option<String> {
        let from = match self.follow(&spot.unit.name, name).map(|reach| reach.target) {
            Some(Target::Item(found)) => found.unit.name.clone(),
            Some(Target::Module(path) | Target::Outside(path)) => path,
            None if name.is_empty() || name.contains('.') => return None,
            None => "builtins".to_owned(),
        };
        from.split('.').next().map(str::to_owned)
    }

    /// Whether what a decorator gives takes the same as the function below it.
    fn keeps(&self, spot: &Spot, mark: &str) -> bool {
        const KEEP: [&str; 18] = ["set_module", "array_function_dispatch", "finalize_array_function_like", "overload", "override", "final", "no_type_check", "type_check_only", "dataclass_transform", "abstractmethod", "deprecated", "lru_cache", "cache", "contextmanager", "asynccontextmanager", "staticmethod", "classmethod", "coroutine"];
        const FROM: [&str; 9] = ["numpy", "builtins", "typing", "typing_extensions", "functools", "abc", "contextlib", "warnings", "types"];
        KEEP.contains(&mark.rsplit('.').next().unwrap_or(mark)) && self.origin(spot, mark).is_some_and(|from| FROM.contains(&from.as_str()))
    }

    /// Whether the decorators of a class make its `__init__` from its fields.
    fn generated(&self, spot: &Spot) -> Option<bool> {
        let class = spot.class()?;
        let mut out = false;
        for mark in &class.wraps {
            let (last, from) = (mark.rsplit('.').next().unwrap_or(mark), self.origin(spot, mark)?);
            match (from.as_str(), last) {
                ("dataclasses", "dataclass") | ("attr" | "attrs", "define" | "frozen" | "mutable" | "s" | "attrs" | "attributes" | "dataclass") => {
                    // `init=False`, `these={...}`, `**options`
                    let given = class.marks.iter().find(|given| given[1..].starts_with(mark.as_str()))?;
                    if ["init", "these", "**", "transform"].iter().any(|word| given.contains(word)) {
                        return None;
                    }
                    out = true;
                }
                ("typing" | "typing_extensions", "final" | "runtime_checkable" | "type_check_only") | ("functools", "total_ordering") => {}
                _ => return None,
            }
        }
        Some(out)
    }

    /// The names that one gives to make an object of a class.
    fn constructor(&self, class: &Spot) -> Option<BTreeSet<String>> {
        class.class()?;
        let line = self.line(class);
        let model = line.owners.iter().any(pydantic);
        let matters = |gap: &String| touches(gap) && !(model && (gap.contains("`BaseModel`") || gap.contains("`ModelMetaclass`")));
        if !self.settled(class) || self.class_gaps(class, "__init__").iter().any(matters) || line.marks.iter().any(|mark| mark == "TypedDict") {
            return None;
        }
        let mut out = BTreeSet::new();
        let first = |name: &str, out: &mut BTreeSet<String>| -> Option<bool> {
            for owner in &line.owners {
                let generated = owner.class().is_some() && self.generated(owner)?;
                let own = self.own(owner, name)?;
                for spot in &own {
                    out.extend(self.parameters(spot)?);
                }
                if name == "__init__" && generated {
                    out.extend(self.fields(&line.owners, false)?);
                    return Some(true);
                }
                if !own.is_empty() {
                    return Some(true);
                }
            }
            Some(false)
        };
        let made = if model { self.modelled(&line.owners, &mut out)? } else { first("__init__", &mut out)? };
        let new = !model && first("__new__", &mut out)?;
        if line.marks.iter().any(|mark| mark == "NamedTuple") {
            out.extend(self.fields(&line.owners, false)?);
        } else if !made && !new && !line.builtins.is_empty() {
            // `dict` and others that are a part of Python have their own ways.
            return None;
        }
        Some(out)
    }

    /// The same for a model of pydantic, whose own `__init__` takes any name and
    /// then looks for a field.
    fn modelled(&self, owners: &[Spot], out: &mut BTreeSet<String>) -> Option<bool> {
        for owner in owners {
            if pydantic(owner) {
                break;
            }
            if self.generated(owner)? || !self.own(owner, "__new__")?.is_empty() {
                return None;
            }
            let own = self.own(owner, "__init__")?;
            for spot in &own {
                out.extend(self.parameters(spot)?);
            }
            if !own.is_empty() {
                return Some(true);
            }
        }
        out.extend(self.fields(owners, true)?);
        Some(true)
    }

    /// All names that may be those of fields. Whatever a class says in a text
    /// may be another name of one, so it counts too.
    fn fields(&self, owners: &[Spot], model: bool) -> Option<BTreeSet<String>> {
        static TEXTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["']([A-Za-z_]\w*)["']"#).expect("a valid pattern"));
        let mut out = BTreeSet::new();
        for owner in owners.iter().take_while(|owner| !pydantic(owner)) {
            for spot in std::iter::once(owner.clone()).chain(self.twin(owner)) {
                if let Node::Value(value) = &spot.item().node {
                    out.extend(value.fields.iter().map(|field| field.name.clone()));
                }
                let Some(class) = spot.class() else { continue };
                let text = spot.module().source(spot.item().line, spot.item().end);
                // A model may let in what it has no field for, or change it first.
                if model && (["allow", "alias_generator", "validator", "class Config("].iter().any(|word| text.contains(word)) || class.scope.items.iter().any(|item| item.name == "model_config" && !matches!(&item.node, Node::Value(value) if value.text.as_deref().is_some_and(|text| text.contains("ConfigDict(") || text.starts_with('{'))))) {
                    return None;
                }
                for name in class.scope.items.iter().map(|item| item.name.as_str()).chain(TEXTS.captures_iter(text).filter_map(|hit| hit.get(1)).map(|name| name.as_str())) {
                    // attrs takes `_name` as `name`.
                    out.extend([name.to_owned(), name.trim_start_matches('_').to_owned()]);
                }
            }
        }
        Some(out)
    }
}

/// Whether something that adds to a class may take the place of what the class
/// declares, and not only bring more.
fn touches(gap: &str) -> bool {
    !gap.contains("`__getattr__`") && !gap.starts_with("a method that")
}

/// Whether this is the class that all models of pydantic are built on.
fn pydantic(spot: &Spot) -> bool {
    spot.unit.name.starts_with("pydantic.") && spot.unit.name.ends_with("main") && spot.item().name == "BaseModel"
}
