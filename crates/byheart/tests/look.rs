//! `byheart look`: what an installed package declares, in one answer.

mod common;
#[path = "look/changed.rs"]
mod changed;
#[path = "look/crates.rs"]
mod crates;
#[cfg(unix)]
#[path = "look/fetch.rs"]
mod fetch;
#[path = "look/go.rs"]
mod go;
#[path = "look/parts.rs"]
mod parts;
#[path = "look/python.rs"]
mod python;
#[path = "look/tasks.rs"]
mod tasks;
#[path = "look/untyped.rs"]
mod untyped;
#[path = "look/usage.rs"]
mod usage;

use std::path::{Path, PathBuf};

use common::{byheart, log, log_of, write, wrote};
use serde_json::{Value, json};
use tempfile::TempDir;

/// A project with a package that has a bit of everything.
struct Shop {
    home: TempDir,
    repo: TempDir,
}

fn shop() -> Shop {
    let shop = Shop { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
    let add = |path: &str, text: &str| write(shop.repo.path(), path, text);
    add("package.json", r#"{ "dependencies": { "shop": "2.1.0" } }"#);
    add("src/deep/a.ts", "");
    add(".git/HEAD", "");
    let package = r#"{ "name": "shop", "version": "2.1.0", "exports": {
        ".": { "types": "./dist/index.d.ts", "default": "./dist/index.js" },
        "./pay": { "types": "./dist/pay.d.ts", "default": "./dist/pay.js" } } }"#;
    add("node_modules/shop/package.json", package);
    let index = r#"import { Money } from "coins";
export { Cart, type CartOptions } from "./cart";
export * from "./list";
export * as Terms from "./terms";
export { inner as outer } from "./list";
export type { Money };
export declare function total(cart: Cart, options?: TotalOptions): Money;
interface TotalOptions {
    /** Adds the tax. More about it here. */
    tax?: boolean;
    /** @default 2 */
    digits?: number;
}
declare const _default: typeof total;
export default _default;
import { Cart } from "./cart";
"#;
    add("node_modules/shop/dist/index.d.ts", index);
    add("node_modules/shop/dist/index.js", "import { Cart } from './cart.js';\nfunction total(cart, options) {\n  return 0;\n}\nexport { total, Cart };\n");
    let cart = r#"/** What a cart can be told. */
export interface CartOptions extends Limits {
    /**
     * Who pays.
     * @deprecated Use `payer` instead.
     */
    owner?: string;
    payer?: Payer;
    onChange?: (what: "added" | "removed") => void;
}
interface Limits {
    /** The most things in it. */
    most?: number;
}
interface Payer {
    name: string;
}
/**
 * Holds what a customer wants to buy. It keeps nothing on disk.
 */
export declare class Cart {
    #things;
    private count;
    constructor(options?: CartOptions);
    /** Puts one thing in. */
    add(thing: string, options?: AddOptions): Promise<void>;
    readonly items: Items;
}
export interface AddOptions {
    /** How many of it. */
    amount?: number;
}
declare class Items {
    /** The first thing. */
    first(): string | undefined;
}
"#;
    add("node_modules/shop/dist/cart.d.ts", cart);
    add("node_modules/shop/dist/cart.js", "class Items {\n  first() {}\n}\nexport class Cart {\n  constructor(options) {}\n  async add(thing, options) {\n    // Once more.\n    this.x = 1;\n  }\n  count() {\n    return 3;\n  }\n}\n");
    add("node_modules/shop/dist/list.d.ts", "declare const inner: 1;\nexport { inner };\nexport type Event = { type: \"cart-emptied\" } | { type: \"cart-paid\" };\n");
    add("node_modules/shop/dist/terms.d.ts", "/** Pay in so many days. */\nexport declare const within: (days: number) => Term;\nexport interface Term { days: number }\n");
    add("node_modules/shop/dist/pay.d.ts", "export { Cart } from \"./cart\";\nexport declare function charge(cart: import(\"./cart\").Cart): void;\n");
    add("node_modules/shop/docs/01-carts.md", "# Carts\n\nWords.\n\n## Adding things\n\nCall `Cart.add` and then `cart.add(` again: `new Cart()`.\n\n## Other\n\nNothing.\n");
    add("node_modules/shop/AGENTS.md", "# Rules\n\nBe kind.\n");
    // It takes a type from another package, which is inside its own folder.
    add("node_modules/shop/node_modules/coins/package.json", r#"{ "name": "coins", "version": "1.0.0", "types": "index.d.ts" }"#);
    add("node_modules/shop/node_modules/coins/index.d.ts", "/** So much of a currency. */\nexport interface Money { cents: number }\n");
    shop
}

impl Shop {
    fn root(&self) -> PathBuf {
        self.repo.path().canonicalize().unwrap()
    }

    fn at(&self, folder: &str, args: &[&str]) -> (Option<i32>, String, String) {
        let done = byheart(self.home.path(), &self.root().join(folder), args, "");
        (done.status.code(), String::from_utf8(done.stdout).unwrap(), String::from_utf8(done.stderr).unwrap())
    }

    /// The answer about names of the package that are there.
    fn look(&self, names: &[&str]) -> String {
        let (code, said, error) = self.at("", &[&["look", "shop"], names].concat());
        assert_eq!((code, error.as_str()), (Some(0), ""), "{said}");
        said
    }
}

#[track_caller]
fn has(text: &str, parts: &[&str]) {
    parts.iter().for_each(|part| assert!(text.contains(part), "no `{part}` in\n{text}"));
}

#[test]
fn without_names_it_lists_the_exports_by_path() {
    let said = shop().look(&[]);
    has(&said, &["shop 2.1.0  (guides: node_modules/shop/AGENTS.md, node_modules/shop/docs)", "\nshop (", "\nshop/pay (2)\n  values: Cart, charge\n", "  types: ", "CartOptions", "Money", "outer", "Terms"]);
    assert!(!said.contains("AddOptions"), "it is not exported by a path\n{said}");
}

#[test]
fn a_name_comes_with_its_paths_places_members_and_options() {
    let said = shop().look(&["Cart", "total", "default"]);
    has(&said, &[
        "## Cart  from 'shop' or 'shop/pay'\nnode_modules/shop/dist/cart.d.ts:21  code: node_modules/shop/dist/cart.js:4\n// Holds what a customer wants to buy. It keeps nothing on disk\nexport declare class Cart {\n",
        "  add(thing: string, options?: AddOptions): Promise<void>; // Puts one thing in\n",
        "## total  from 'shop'\nnode_modules/shop/dist/index.d.ts:7  code: node_modules/shop/dist/index.js:2\n",
        "## types used above\n",
        "  tax?: boolean; // Adds the tax\n",
        "  digits?: number; // default: 2\n",
        "  owner?: string; // deprecated: Use `payer` instead.\n",
        "  amount?: number; // How many of it\n",
        // What an option type is made of, and what its options take.
        "  most?: number; // The most things in it\n",
        "interface Payer {\n  name: string;\n}\n",
        // From another package.
        "// So much of a currency\nexport interface Money { cents: number }\n",
        "## default  from 'shop'\n",
    ]);
    assert!(!said.contains("#things") && !said.contains("private count"), "{said}");
}

#[test]
fn members_are_followed_through_types_and_namespaces() {
    let said = shop().look(&["Cart.add", "Cart.items.first", "Terms.within", "outer", "total.tax", "Money.cents"]);
    has(&said, &[
        "## Cart.add  from 'shop' or 'shop/pay'\nnode_modules/shop/dist/cart.d.ts:26  code: node_modules/shop/dist/cart.js:6\n// Puts one thing in\nadd(thing: string",
        "## Cart.items.first  from 'shop' or 'shop/pay'\nnode_modules/shop/dist/cart.d.ts:35  code: node_modules/shop/dist/cart.js:2\n",
        "## Terms.within  from 'shop'\nnode_modules/shop/dist/terms.d.ts:2",
        "// Pay in so many days\nexport declare const within: (days: number) => Term;\n",
        "## outer  from 'shop'\nnode_modules/shop/dist/list.d.ts:1",
        "## total.tax  from 'shop': an option",
        "in TotalOptions:\n// Adds the tax. More about it here\ntax?: boolean;\n",
        "## Money.cents  from 'shop'\nnode_modules/shop/node_modules/coins/index.d.ts:2",
    ]);
}

#[test]
fn what_is_not_exported_is_told_and_what_is_not_there_has_neighbours() {
    let shop = shop();
    let said = shop.look(&["AddOptions", "payer", "within", "cart-paid", "Card", "Cart.push", "Terms.Within"]);
    has(&said, &[
        "## AddOptions: declared in shop, but not exported by shop\nnode_modules/shop/dist/cart.d.ts:",
        "## payer: no export",
        "in CartOptions:\npayer?: Payer;\n",
        "## within: exported as Terms.within from 'shop'\n",
        "## cart-paid: no export, but a value in\n",
        "## Card: not exported by shop. Close: Cart",
        "## Cart.push: no such member. There are: ",
        "## Terms.Within: it is `within`, from 'shop'\n",
    ]);
    let (code, said, _) = shop.at("", &["look", "shop", "Card", "Cart.push"]);
    assert_eq!(code, Some(1), "nothing was found\n{said}");
    has(&said, &["## Card: not exported", "## Cart.push: no such member"]);
}

#[test]
fn the_guides_that_cover_a_name_are_named() {
    let said = shop().look(&["Cart.add"]);
    has(&said, &["## in its guides\nnode_modules/shop/docs/01-carts.md:5  ## Adding things (4 lines)\nCall `Cart.add` and then `cart.add(` again: `new Cart()`.\n"]);
    assert!(!said.contains("## Other") && !said.contains("AGENTS.md:"), "{said}");
}

#[test]
fn a_path_that_would_not_load_is_no_advice() {
    let shop = shop();
    let add = |path: &str, text: &str| write(shop.repo.path(), path, text);
    add("node_modules/mock/package.json", r#"{ "name": "mock", "version": "3.0.0", "exports": { ".": { "types": "./index.d.ts", "default": "./index.js" }, "./graph": { "types": "./graph.d.ts", "default": "./graph.js" } }, "peerDependencies": { "graphs": ">=1" }, "peerDependenciesMeta": { "graphs": { "optional": true } } }"#);
    add("node_modules/mock/index.d.ts", "export declare const http: string;\n");
    add("node_modules/mock/index.js", "export const http = '';\n");
    add("node_modules/mock/graph.d.ts", "export { http } from './index';\nexport declare const graph: string;\n");
    add("node_modules/mock/graph.js", "import { parse } from 'graphs';\nexport { http } from './index.js';\nexport const graph = parse();\n");
    let look = |names: &[&str]| shop.at("", &[&["look", "mock"], names].concat()).1;
    has(&look(&["graph", "http"]), &["## graph  from 'mock/graph' (fails to load here: it needs graphs, which is not installed)\n", "## http  from 'mock'\n"]);
    has(&look(&[]), &["\nmock/graph (2)  fails to load here: it needs graphs, which is not installed\n", "\nmock (1)\n"]);
    add("node_modules/graphs/package.json", "{}");
    has(&look(&["graph", "http"]), &["## graph  from 'mock/graph'\n", "## http  from 'mock' or 'mock/graph'\n"]);
}

#[test]
fn short_code_is_given_with_a_function() {
    let shop = shop();
    has(&shop.look(&["Cart.add"]), &["## how it is written\n// node_modules/shop/dist/cart.js:6\nasync add(thing, options) {\n  this.x = 1;\n}\n"]);
    // What is private says how the rest behaves.
    has(&shop.look(&["Cart.count"]), &["## Cart.count  from 'shop' or 'shop/pay': private, so only to read\n", "count() {\n  return 3;\n}\n"]);
    assert!(!shop.look(&["CartOptions"]).contains("how it is written"));
}

#[test]
fn it_works_from_every_folder_of_a_project() {
    let shop = shop();
    let want = shop.look(&["Cart.add"]);
    for folder in ["src/deep", "node_modules/shop/dist"] {
        let (code, said, error) = shop.at(folder, &["look", "shop", "Cart.add"]);
        assert_eq!(code, Some(0), "{error}");
        has(&said, &["## Cart.add  from 'shop'", "code: node_modules/shop/dist/cart.js:6"]);
    }
    let root = shop.root();
    let other = tempfile::tempdir().unwrap();
    let done = byheart(shop.home.path(), other.path(), &["--repo", root.to_str().unwrap(), "look", "shop", "Cart.add"], "");
    assert_eq!(String::from_utf8(done.stdout).unwrap(), want);
    let (_, said, _) = shop.at("", &["look", "shop/pay", "charge"]);
    has(&said, &["## charge  from 'shop/pay'\n"]);
}

#[cfg(unix)]
#[test]
fn a_package_behind_a_link_is_found() {
    // The layout of pnpm: what a package needs is beside its real folder.
    let shop = shop();
    let add = |path: &str, text: &str| write(shop.repo.path(), path, text);
    add("node_modules/.pnpm/till@1.0.0/node_modules/till/package.json", r#"{ "name": "till", "version": "1.0.0", "types": "index.d.ts" }"#);
    add("node_modules/.pnpm/till@1.0.0/node_modules/till/index.d.ts", "export { ring } from 'bell';\n");
    add("node_modules/.pnpm/till@1.0.0/node_modules/bell/package.json", r#"{ "name": "bell", "version": "1.0.0", "types": "index.d.ts" }"#);
    add("node_modules/.pnpm/till@1.0.0/node_modules/bell/index.d.ts", "export declare function ring(loud: boolean): void;\n");
    std::os::unix::fs::symlink(".pnpm/till@1.0.0/node_modules/till", shop.root().join("node_modules/till")).unwrap();
    let (code, said, error) = shop.at("", &["look", "till", "ring"]);
    assert_eq!(code, Some(0), "{error}");
    has(&said, &["## ring  from 'till'\n", "export declare function ring(loud: boolean): void;"]);
}

#[test]
fn types_may_come_from_elsewhere_or_not_at_all() {
    let shop = shop();
    let add = |path: &str, text: &str| write(shop.repo.path(), path, text);
    add("node_modules/old/package.json", r#"{ "name": "old", "version": "1.0.0", "main": "lib/old.js" }"#);
    add("node_modules/old/lib/old.js", "exports.start = function () {};\n");
    add("node_modules/bare/package.json", r#"{ "name": "bare", "version": "3.0.0", "main": "lib/bare.js" }"#);
    add("node_modules/bare/lib/bare.js", "'use strict';\nexports.start = function (port) {};\n");
    add("node_modules/@types/old/package.json", r#"{ "name": "@types/old", "version": "1.0.4", "types": "index.d.ts" }"#);
    add("node_modules/@types/old/index.d.ts", "declare function old(port: number): old.Server;\ndeclare namespace old {\n  interface Server { stop(): void }\n  function start(): void;\n}\nexport = old;\n");
    let (code, said, error) = shop.at("", &["look", "old", "start", "Server.stop"]);
    assert_eq!(code, Some(0), "{error}");
    has(&said, &["old 1.0.0", "@types/old", "function start(): void;", "stop(): void"]);
    let (code, said, _) = shop.at("", &["look", "bare", "start"]);
    has(&said, &["bare 3.0.0", "node_modules/bare/lib/bare.js:2"]);
    assert_eq!(code, Some(0), "{said}");
    let (code, said, _) = shop.at("", &["look", "bare"]);
    has(&said, &["node_modules/bare/lib/bare.js"]);
    assert_eq!(code, Some(0), "{said}");
}

#[test]
fn what_cannot_be_read_is_an_error() {
    let shop = shop();
    for name in ["nowhere", "@some/where", "node:fs", "./src", ""] {
        let (code, said, error) = shop.at("", &["look", name, "x"]);
        assert_eq!((code, said.as_str()), (Some(2), ""), "{name}");
        assert_eq!(error.lines().count(), 1, "{error}");
    }
}

/// A package whose declarations are far more than one answer can hold.
fn crowd(shop: &Shop) {
    let mut text = String::new();
    for at in 0..60 {
        text.push_str(&format!("/** Makes the thing with number {at}, and says in many words what that means. */\nexport declare function make{at}(options: Make{at}Options): void;\nexport interface Make{at}Options {{\n"));
        (0..30).for_each(|option| text.push_str(&format!("  /** Sets the option with number {option} of this thing here. */\n  option{option}?: \"a long value\" | \"another long value\";\n")));
        text.push_str("}\n");
    }
    text.push_str("export interface Wide {\n");
    (0..900).for_each(|at| text.push_str(&format!("  /** The member with number {at}. */\n  member{at}: \"a long value\" | \"another long value\";\n")));
    text.push_str("}\n");
    write(shop.repo.path(), "node_modules/crowd/package.json", r#"{ "name": "crowd", "version": "1.0.0", "types": "index.d.ts" }"#);
    write(shop.repo.path(), "node_modules/crowd/index.d.ts", &text);
}

#[test]
fn an_answer_stays_short_and_says_what_it_left_out() {
    let shop = shop();
    crowd(&shop);
    let look = |names: &[String]| {
        let args: Vec<&str> = ["look", "crowd"].into_iter().chain(names.iter().map(String::as_str)).collect();
        let (code, said, _) = shop.at("", &args);
        assert_eq!(code, Some(0));
        assert!(said.chars().count() < 27_000, "{} characters", said.chars().count());
        said
    };
    // Types are the first to go. Every asked name still has its signature.
    let names: Vec<String> = (0..60).map(|at| format!("make{at}")).collect();
    let said = look(&names);
    names.iter().for_each(|name| has(&said, &[&format!("## {name}  from 'crowd'\n"), &format!("export declare function {name}(options: ")]));
    let last = said.lines().rfind(|line| line.starts_with("// Left out: ")).unwrap();
    assert!(said.trim_end().ends_with("not to confirm this."), "the end says that this is enough");
    assert!(last.contains("more types: byheart look crowd Make") && last.contains(" more)"), "{last}");

    // One that is too long for itself is cut, with the way to the rest of it.
    let said = look(&["Wide".into(), "make1".into()]);
    has(&said, &["  member0: ", " more lines\n", "## make1  from 'crowd'\n", "\n// Left out: ", "byheart look crowd Wide"]);

    // Alone it would be cut again, so the way leads to the file.
    let said = look(&["Wide".into()]);
    has(&said, &["  member0: ", " more lines\n", "\n// Left out: the end of Wide: sed -n '"]);

    // Even more names than fit: those left out are named.
    let many: Vec<String> = (0..60).flat_map(|at| [format!("make{at}"), format!("Make{at}Options"), format!("Make{at}Options.option1"), format!("Make{at}Options.option2"), format!("Make{at}Options.option3"), format!("Make{at}Options.option4"), format!("Make{at}Options.option5")]).collect();
    let said = look(&many);
    let last = said.lines().rfind(|line| line.starts_with("// Left out: ")).unwrap();
    assert!(last.contains("names that did not fit: byheart look crowd Make"), "{last}");
}

#[test]
fn options_say_where_they_go() {
    let shop = shop();
    write(shop.repo.path(), "node_modules/lanes/package.json", r#"{ "name": "lanes", "version": "1.0.0", "types": "index.d.ts" }"#);
    let types = r#"
export interface PaceOptions { max: number }
export interface BaseOptions { pace?: PaceOptions }
export interface RunnerOptions extends BaseOptions { name?: string }
interface Inner { pace: PaceOptions }
declare function secret(pace: PaceOptions): void;
export declare class Runner {
    constructor(name: string, options?: RunnerOptions);
    slow(pace: PaceOptions): void;
    private hidden(pace: PaceOptions): void;
}
export declare function run<P extends PaceOptions>({ pace }: { pace: P }, often: number): void;
export {};
"#;
    write(shop.repo.path(), "node_modules/lanes/index.d.ts", types);
    let (_, said, _) = shop.at("", &["look", "lanes", "PaceOptions", "RunnerOptions", "Runner"]);
    has(&said, &["// goes into: run({...}, often); BaseOptions.pace, for new Runner(name, options); Runner.slow(pace)\n", "// goes into: new Runner(name, options)\n"]);
    ["secret", "Inner", "hidden(pace)"].iter().for_each(|private| assert!(!said.lines().any(|line| line.starts_with("// goes into") && line.contains(private)), "{said}"));
}

#[test]
fn what_it_prints_counts_as_read() {
    let shop = shop();
    let root = shop.root();
    let code = "import { total } from \"shop\";\nimport { charge } from \"shop/pay\";\n";
    let file = write(&root, "src/b.ts", code);
    let said = shop.look(&["total"]);
    let calls = [json!(["Bash", { "command": "byheart look shop total" }, said]), wrote(&file)];
    log(&log_of(shop.home.path(), &root, "one"), &root, 0, &json!({}), &calls);
    let (_, audit, _) = shop.at("", &["audit", "--json"]);
    let audit: Value = serde_json::from_str(&audit).unwrap();
    let origin = |name: &str| audit[0]["findings"].as_array().unwrap().iter().find(|finding| finding["text"] == name).unwrap_or_else(|| panic!("no {name} in {audit}"))["origin"].clone();
    assert_ne!(origin("total"), "heart", "{audit}");
    assert_eq!(origin("charge"), "heart", "{audit}");
}

fn start(shop: &Shop, agent: &str, payload: &Value) -> String {
    let done = byheart(shop.home.path(), &shop.root(), &["nudge", "--agent", agent], &payload.to_string());
    assert!(done.status.success());
    String::from_utf8(done.stdout).unwrap()
}

#[test]
fn agents_hear_of_it_as_they_start() {
    let shop = shop();
    let root = shop.root();
    for event in ["SessionStart", "SubagentStart"] {
        let answer: Value = serde_json::from_str(&start(&shop, "claude", &json!({ "hook_event_name": event, "cwd": root.join("src/deep") }))).unwrap();
        assert_eq!(answer["hookSpecificOutput"]["hookEventName"], event);
        let said = answer["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
        assert!(said.starts_with("Installed here: shop 2.1.0. ") && said.lines().count() <= 5 && said.contains("look <package> <names>") && said.contains("found by what it does, in quotes") && said.contains("a call of its own"), "{said}");
    }
    let cursor = start(&shop, "cursor", &json!({ "hook_event_name": "sessionStart", "workspace_roots": [root] }));
    has(&cursor, &["additional_context", "look <package> <names>"]);
    has(&start(&shop, "copilot", &json!({ "cwd": root, "source": "new" })), &["look <package> <names>"]);
    // A tool call that wrote nothing wrong is still met with silence.
    assert_eq!(start(&shop, "claude", &json!({ "hook_event_name": "PostToolUse", "cwd": root, "tool_name": "Bash", "tool_input": { "command": "ls" }, "tool_response": {} })), "");
}

#[test]
fn a_project_without_packages_hears_nothing() {
    let shop = shop();
    let told = |folder: &Path| start(&shop, "claude", &json!({ "hook_event_name": "SessionStart", "cwd": folder }));
    let other = tempfile::tempdir().unwrap();
    assert_eq!(told(other.path()), "", "no package.json");
    write(other.path(), "package.json", r#"{ "dependencies": { "shop": "1" } }"#);
    assert_eq!(told(other.path()), "", "nothing is installed");
    std::fs::create_dir(other.path().join("node_modules")).unwrap();
    assert_ne!(told(other.path()), "");
    write(other.path(), "package.json", r#"{ "name": "x" }"#);
    assert_eq!(told(other.path()), "", "it depends on nothing");
    assert_eq!(told(Path::new("/not/there")), "");
}

#[test]
fn init_announces_it_once_and_takes_it_back() {
    let shop = shop();
    let init = |more: &[&str]| {
        let (code, _, error) = shop.at("", &[&["init", "--agent", "claude"], more].concat());
        assert_eq!(code, Some(0), "{error}");
        std::fs::read_to_string(shop.home.path().join(".claude/settings.json")).unwrap()
    };
    let own = json!({ "hooks": { "SessionStart": [{ "hooks": [{ "type": "command", "command": "mine" }] }] } });
    write(shop.home.path(), ".claude/settings.json", &own.to_string());
    let once = init(&[]);
    let settings: Value = serde_json::from_str(&once).unwrap();
    for event in ["SessionStart", "SubagentStart", "PostToolUse"] {
        let count = settings["hooks"][event].to_string().matches("nudge --agent claude").count();
        assert_eq!(count, 1, "{event} in {settings}");
    }
    assert_eq!(init(&[]), once, "a second time changes nothing");
    let left: Value = serde_json::from_str(&init(&["--remove"])).unwrap();
    assert_eq!(left, own);
}
