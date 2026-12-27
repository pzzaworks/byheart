//! Packages without types: what their code says.

use super::{Shop, has, shop};
use super::common::write;

fn bare(files: &[(&str, &str)]) -> Shop {
    let shop = shop();
    write(shop.repo.path(), "node_modules/bare/package.json", r#"{ "name": "bare", "version": "3.0.0", "main": "index.js" }"#);
    files.iter().for_each(|(path, text)| drop(write(shop.repo.path(), &format!("node_modules/bare/{path}"), text)));
    shop
}

fn ask(shop: &Shop, names: &[&str]) -> String {
    let (code, said, error) = shop.at("", &[&["look", "bare"], names].concat());
    assert_eq!((code, error.as_str()), (Some(0), ""), "{said}");
    said
}

#[test]
fn what_a_commonjs_package_takes_is_read_from_its_code() {
    let shop = bare(&[
        ("index.js", "'use strict'\n\nvar Queue = require('./lib/queue')\nconst { wait: pause } = require('./lib/wait')\n\nexports = module.exports = connect\n\n/**\n * Opens a connection.\n *\n * @param {string} url where to\n * @param {{ port: number }} [options]\n *   how to go there\n * @returns {Promise<Queue>} when it is open\n */\nfunction connect (url, options) {\n  var opts = options || {}\n  return [options.port, options.host || 'x', options.toString()]\n}\n\nexports.Queue = Queue\nexports.pause = pause\nexports.LIMIT = 5\nexports.late = make(function (a) {})\nconnect.all = async (urls, { retries = 3, wait: [first] = [1] } = {}, ...rest) => {}\nconnect.other = require('elsewhere').thing\n"),
        ("lib/queue.js", "class Base {\n  /** Stops it. */\n  close(force = false) {}\n}\nmodule.exports = class Queue extends Base {\n  static of(name) {}\n  #secret() {}\n  _own() {}\n  constructor(name, config) {\n    super()\n    const { size = 10, name: label } = config\n  }\n  /** Puts one in. */\n  async add(job, opts) {\n    return arguments.length\n  }\n  get size() {}\n}\n"),
        ("lib/wait.js", "exports.wait = ms => new Promise(done => setTimeout(done, ms))\n"),
    ]);
    let said = ask(&shop, &[]);
    has(&said, &[
        "bare ships no types, and @types/bare is not installed.\nIts code begins in node_modules/bare/index.js\nRead from the code, not from types",
        "\nbare (7)\n",
        "  bare(url, options) // the module itself // Opens a connection\n",
        "  class Queue extends Base // new Queue(name, config)\n",
        "  pause(ms)\n",
        "  LIMIT = 5\n",
        "  async all(urls, { retries = 3, wait: [first] = [1] } = {}, ...rest)\n",
        "  other // handed on from another package: byheart look elsewhere thing\n",
        "  exported, too, but the code does not say plainly what they are: late\n",
    ]);
    let said = ask(&shop, &["connect", "Queue", "Queue.add", "Queue.close", "all", "other"]);
    has(&said, &[
        "## connect  from 'bare': what `require('bare')` itself gives, not a name in it\nnode_modules/bare/index.js:16\n// Opens a connection\nconnect(url, options)\n",
        "//   url: string - where to\n//   [options]: { port: number } - how to go there\n//   returns: Promise<Queue> - when it is open\n// reads from `options`: port, host\n",
        "## Queue  from 'bare'\nnode_modules/bare/lib/queue.js:5\nclass Queue extends Base {\n  static of(name)\n  constructor(name, config)\n  async add(job, opts) // Puts one in\n  get size()\n}\n// takes from `config`: { size = 10, name: label }\n",
        "## Queue.add  from 'bare'\nnode_modules/bare/lib/queue.js:14\n// Puts one in\nasync add(job, opts)\n// its code reads `arguments` too",
        "## Queue.close  from 'bare'\nnode_modules/bare/lib/queue.js:3\n// Stops it\nclose(force = false)\n",
        "## other  from 'bare': it is handed on from another package: byheart look elsewhere thing\n",
    ]);
}

#[test]
fn what_a_module_package_takes_is_read_from_its_code() {
    let shop = bare(&[
        ("package.json", r#"{ "name": "bare", "version": "3.0.0", "type": "module", "exports": { ".": { "import": "./index.js", "require": "./old.cjs" }, "./more": "./more.js" } }"#),
        ("index.js", "import { stop as halt } from './more.js'\nexport * from './more.js'\nexport * as all from './more.js'\nexport { halt, start }\n/** Starts it. */\nconst start = async function (port = 80) {}\nexport const [one] = [1], two = (a, b) => a\nexport default class extends Array { push(x) {} }\n"),
        ("more.js", "/** Stops it. */\nexport function stop(hard) {}\nexport let count = 0\n"),
        ("old.cjs", "\"use strict\";\nmodule.exports = {};\n"),
    ]);
    let said = ask(&shop, &["start", "halt", "stop", "all.stop", "two", "default.push"]);
    has(&said, &[
        "## start  from 'bare'\nnode_modules/bare/index.js:6\n// Starts it\nasync start(port = 80)\n",
        "## halt  from 'bare'\nnode_modules/bare/more.js:2\n// Stops it\nhalt(hard)\n",
        "## stop  from 'bare'\n",
        "## all.stop  from 'bare'\nnode_modules/bare/more.js:2\n",
        "## two  from 'bare'\nnode_modules/bare/index.js:7\ntwo(a, b)\n",
        "## default.push  from 'bare'\nnode_modules/bare/index.js:8\npush(x)\n",
    ]);
    let (_, said, _) = shop.at("", &["look", "bare/more"]);
    has(&said, &["\nbare/more (2)\n  count = 0\n  stop(hard) // Stops it\n"]);
}

#[test]
fn what_compilers_and_bundlers_write_is_followed() {
    let shop = bare(&[
        ("index.js", "\"use strict\";\nObject.defineProperty(exports, \"__esModule\", { value: true });\nexports.run = exports.made = void 0;\n__exportStar(require(\"./star\"), exports);\nvar tool_1 = require(\"./tool\");\nObject.defineProperty(exports, \"tool\", { enumerable: true, get: function () { return tool_1.tool; } });\nconst made_1 = __importDefault(require(\"./made\"));\nexports.made = made_1.default;\nfunction run(a) {}\nexports.run = run;\n"),
        ("star.js", "exports.star = (x) => x;\n"),
        ("tool.js", "var src_exports = {};\n__export(src_exports, {\n  tool: () => tool\n});\nmodule.exports = __toCommonJS(src_exports);\nfunction tool(b, c) {}\n0 && (module.exports = { tool });\n"),
        ("made.js", "function Made(d) {}\nMade.prototype.go = function go(e) {};\nmodule.exports = Made;\n"),
    ]);
    let said = ask(&shop, &["run", "star", "tool", "made", "made.go"]);
    has(&said, &["\nrun(a)\n", "\nstar(x)\n", "\ntool(b, c)\n", "\nmade(d)\n// new: go(e)\n", "\ngo(e)\n"]);
}

#[test]
fn what_cannot_be_followed_is_answered_as_before() {
    let shop = bare(&[(
        "index.js",
        "if (process.env.FAST) {\n  module.exports = require('./fast')\n} else {\n  module.exports = require('./slow')\n}\nexports.twice = function (a) {}\nif (x) exports.once = function (a) {}\nexports.twice = function (b) {}\nexports.bound = function (a) {}.bind(this)\nexports.wrapped = wrap(function (a) {})\nexports.outer = require('../../secret.js').key\n",
    )]);
    write(shop.repo.path(), "secret.js", "exports.key = 'hush'\n");
    let said = ask(&shop, &["twice", "once", "bound", "wrapped"]);
    has(&said, &["## twice  code: node_modules/bare/index.js:6\n", "## bound  code: node_modules/bare/index.js:9\n", "## wrapped  code: node_modules/bare/index.js:10\n"]);
    assert!(!said.contains("(a)") && !said.contains("(b)") && !said.contains("Read from the code"), "none of them is certain\n{said}");
    let said = ask(&shop, &["outer"]);
    assert!(!said.contains("hush"), "nothing outside of the package is read\n{said}");
    // Code that was made small has no names to show.
    let dense = bare(&[("index.js", &format!("exports.a=function(b,c){{{}}};", "b(c);".repeat(200)))]);
    let (_, said, _) = dense.at("", &["look", "bare", "a"]);
    assert!(!said.contains("a(b, c)"), "{said}");
}

#[test]
fn words_find_what_code_without_types_does() {
    let shop = bare(&[("index.js", "/** Opens a connection to a server. */\nexports.dial = function (url, options) {}\n/** Paints it. */\nexports.paint = function (color) {}\n")]);
    let said = ask(&shop, &["connect to a server"]);
    has(&said, &["dial  from 'bare'  node_modules/bare/index.js:2\n  dial(url, options) // Opens a connection to a server\n"]);
    assert!(!said.contains("paint(color)"), "{said}");
}
