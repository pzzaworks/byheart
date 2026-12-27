//! The same for Python packages: what the installed version declares.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::common::{byheart, log, log_of, write, wrote};
use super::has;

const SITE: &str = ".venv/lib/python3.13/site-packages";

/// A project with an environment, into which nothing was installed for real.
pub struct Den {
    home: TempDir,
    repo: TempDir,
}

impl Den {
    /// `asked` are the dependencies of the project: `"tiny>=2", "other"`.
    pub fn new(asked: &str) -> Self {
        let den = Self { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
        den.file("pyproject.toml", &format!("[project]\nname = \"den\"\nversion = \"0.1.0\"\ndependencies = [{asked}]\n"));
        den.file(".venv/pyvenv.cfg", "home = /usr/bin\nversion = 3.13.1\n");
        den.file(".git/HEAD", "");
        den
    }

    pub fn file(&self, path: &str, text: &str) -> PathBuf {
        write(self.repo.path(), path, text)
    }

    /// Installs a package: `about` is what follows its name and version.
    pub fn has(&self, name: &str, version: &str, about: &str, files: &[(&str, &str)]) -> &Self {
        self.has_in(SITE, name, version, about, files)
    }

    fn has_in(&self, site: &str, name: &str, version: &str, about: &str, files: &[(&str, &str)]) -> &Self {
        let info = format!("{}-{version}.dist-info", name.replace('-', "_"));
        self.file(&format!("{site}/{info}/METADATA"), &format!("Metadata-Version: 2.4\nName: {name}\nVersion: {version}\n{about}"));
        let record: String = files.iter().map(|(path, _)| format!("{path},sha256=x,1\n")).collect();
        self.file(&format!("{site}/{info}/RECORD"), &format!("{info}/METADATA,,\n{record}"));
        for (path, text) in files {
            self.file(&format!("{site}/{path}"), text);
        }
        self
    }

    pub fn look_in(&self, folder: &str, args: &[&str]) -> (i32, String, String) {
        let out = byheart(self.home.path(), &self.repo.path().join(folder), &[&["look"], args].concat(), "");
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    pub fn look(&self, args: &[&str]) -> String {
        let (code, out, error) = self.look_in("", args);
        assert_eq!(code, 0, "{out}\n{error}");
        out
    }

    /// What an agent hears right after it wrote this into the project.
    fn told(&self, code: &str) -> String {
        let root = self.repo.path().canonicalize().unwrap();
        let file = write(&root, "app/main.py", code);
        let input = json!({ "hook_event_name": "PostToolUse", "session_id": "one", "cwd": root, "tool_name": "Write", "tool_input": { "file_path": file, "content": code }, "tool_response": {} });
        String::from_utf8(byheart(self.home.path(), &root, &["nudge", "--agent", "claude"], &input.to_string()).stdout).unwrap()
    }

    /// The same for what is not all there.
    fn lacks(&self, args: &[&str]) -> String {
        let (code, out, error) = self.look_in("", args);
        assert_ne!(code, 0, "{out}\n{error}");
        out + &error
    }
}

fn hasnt(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(!text.contains(part), "{part} is in\n{text}");
    }
}

/// A client with what one meets in many packages.
pub fn tiny() -> Den {
    let den = Den::new("\"tiny>=2\"");
    den.has("tiny", "2.1.0", "Summary: A tiny client.\nProvides-Extra: fast\nRequires-Dist: speedups>=1; extra == \"fast\"\n\n# Tiny\n\n## Timeouts\n\nUse `Timeout` with `Client` to give up early.\n", &[
        ("tiny/__init__.py", "\"\"\"A tiny client.\"\"\"\nfrom ._client import Client, AsyncClient\nfrom ._config import *\nfrom ._api import get\nfrom ._errors import TinyError\n\n__version__ = \"2.1.0\"\n__all__ = [\"Client\", \"AsyncClient\", \"Timeout\", \"Retry\", \"get\", \"TinyError\"]\n"),
        ("tiny/_config.py", "__all__ = [\"Timeout\", \"Retry\"]\n\nclass Timeout:\n    \"\"\"How long to wait.\n\n    >>> client = Client(timeout=Timeout(5))\n    >>> client.get(\"/\")\n    \"\"\"\n\n    def __init__(self, total: float | None = None, *, connect: float = 1.0) -> None:\n        self.total = total\n        self.connect = connect\n\nclass Retry:\n    count: int = 3\n\nclass Unlisted:\n    pass\n"),
        ("tiny/_client.py", "from __future__ import annotations\nimport typing\nfrom ._config import Timeout\n\nParams = typing.Union[dict, str]\n\nclass BaseClient:\n    def __init__(self, *, timeout: Timeout | None = None) -> None:\n        \"\"\"\n        Args:\n            timeout: When to give up.\n        \"\"\"\n        self.timeout = timeout\n\n    def build(self, url: str) -> Request:\n        \"\"\"Makes a request.\"\"\"\n        return Request(url)\n\nclass Request:\n    def __init__(self, url: str) -> None:\n        self.url = url\n\nclass Client(BaseClient):\n    \"\"\"Talks to a server.\"\"\"\n\n    def __enter__(self) -> Client:\n        return self\n\n    @property\n    def closed(self) -> bool:\n        \"\"\"Whether it is closed.\"\"\"\n        return False\n\n    @classmethod\n    def of(cls, url: str) -> Client:\n        return cls()\n\n    @staticmethod\n    def join(a: str, /, b: str) -> str:\n        return a + b\n\n    def get(self, url: str, *, params: Params | None = None, timeout: Timeout | None = None) -> Response:\n        \"\"\"Sends a GET.\n\n        :param url: where to\n        :param params: the query\n        \"\"\"\n        request = self.build(url)\n        return self.send(request)\n\nclass AsyncClient(BaseClient):\n    async def get(self, url: str) -> Response:\n        ...\n\nclass Response:\n    status: int\n"),
        ("tiny/_api.py", "from ._client import Client, Response\n\ndef get(url: str, *, client: Client | None = None) -> Response:\n    \"\"\"Sends a GET with a client of its own.\"\"\"\n    return (client or Client()).get(url)\n"),
        ("tiny/_errors.py", "class TinyError(Exception):\n    \"\"\"Something went wrong.\"\"\"\n"),
        ("tiny/extra/__init__.py", ""),
        ("tiny/extra/tools.py", "import speedups\n\ndef hurry(times: int = 1) -> int:\n    return speedups.hurry(times)\n"),
        ("tiny/tests/test_client.py", "class Secret:\n    pass\n"),
    ]);
    den
}

#[test]
fn without_names_it_lists_what_is_public() {
    let out = tiny().look(&["tiny"]);
    has(&out, &["tiny 2.1.0", "// A tiny client", "Extras that are off: fast (needs speedups)", "classes: AsyncClient, Client, Retry, Timeout", "exceptions: TinyError", "functions: get", "tiny.extra.tools", "hurry"]);
    hasnt(&out, &["Unlisted", "Secret", "BaseClient"]);
}

#[test]
fn a_name_comes_with_its_import_signature_docs_and_types() {
    let den = tiny();
    let out = den.look(&["tiny", "Client.get", "Timeout"]);
    has(&out, &[
        "## Client.get  from tiny import Client\ntiny/_client.py:42\n// Sends a GET\n",
        "  url: str, // where to\n  *,\n  params: Params | None = None, // the query\n  timeout: Timeout | None = None,\n) -> Response",
        "## Timeout  from tiny import Timeout",
        "def __init__(self, total: float | None = None, *, connect: float = 1.0) -> None",
        "// goes into: ",
        "Params = typing.Union[dict, str]",
        ">>> client = Client(timeout=Timeout(5))",
        "    request = self.build(url)\n    return self.send(request)",
        "## Timeouts",
    ]);
    let out = den.look(&["tiny", "Client"]);
    has(&out, &["class Client(BaseClient):", "# from BaseClient:\n", "timeout: Timeout | None = None, // When to give up", "closed: bool // Whether it is closed; a property", "@classmethod def of(cls, url: str) -> Client", "@staticmethod def join(a: str, /, b: str) -> str", "# from BaseClient: build, timeout", "works with: `with`"]);
    has(&den.look(&["tiny", "AsyncClient.get()"]), &["async def get(self, url: str) -> Response"]);
}

#[test]
fn members_come_from_bases_too() {
    let den = tiny();
    has(&den.look(&["tiny", "Client.build"]), &["## Client.build  from tiny import Client", "// it has this from BaseClient", "def build(self, url: str) -> Request"]);
    has(&den.look(&["tiny", "Client.timeout"]), &["timeout: "]);
    has(&den.look(&["tiny", "TinyError.add_note"]), &["it has this from `Exception`, a part of Python"]);
    // Another package may have the base.
    den.has("child", "1.0", "", &[("child/__init__.py", "from tiny import Client\n\nclass Child(Client):\n    def own(self) -> None: ...\n")]);
    has(&den.look(&["child", "Child.build", "Child.own"]), &["## Child.build  from child import Child", "it has this from BaseClient", "def own(self) -> None"]);
}

#[test]
fn only_what_was_read_in_full_is_denied() {
    let den = tiny();
    let out = den.lacks(&["tiny", "Client.gett", "Cliemt", "Client.nothing"]);
    has(&out, &["## Client.gett: no such member. Close: get", "## Cliemt: not in tiny. Close: tiny.Client", "## Client.nothing: no such member"]);
    hasnt(&out, &["may be there"]);
    // Each of these can bring names that do not stand anywhere.
    for (why, text) in [
        ("`setattr`", "class A:\n    pass\n\nfor word in open(\"words\"):\n    setattr(A, word, 1)\n"),
        ("`__getattr__`", "class A:\n    def __getattr__(self, name):\n        return name\n"),
        ("the metaclass `Meta`", "class Meta(type):\n    def __new__(mcs, name, bases, space):\n        cls = super().__new__(mcs, name, bases, space)\n        setattr(cls, \"more\", 1)\n        return cls\n\nclass A(metaclass=Meta):\n    pass\n"),
        ("`gone.Base`", "import gone\n\nclass A(gone.Base):\n    pass\n"),
        ("the decorator `@grow`", "def grow(cls):\n    setattr(cls, \"more\", 1)\n    return cls\n\n@grow\nclass A:\n    pass\n"),
        ("cannot be parsed", "class A:\n    def one(self): ...\n    def two(self:::\n    def three(self): ...\n"),
    ] {
        den.has("loose", "1.0", "", &[("loose/__init__.py", text)]);
        has(&den.lacks(&["loose", "A.b"]), &["## A.b: not seen in A, but it may be there", why, "before you decide"]);
    }
    for (why, text) in [
        ("`globals()`", "for word in open(\"words\"):\n    globals()[word] = 1\n"),
        ("the `__getattr__` of `loose`", "def __getattr__(name):\n    return load(name)\n"),
        ("`gone` (`loose` hands on all of it", "from gone import *\n"),
    ] {
        den.has("loose", "1.0", "", &[("loose/__init__.py", text)]);
        has(&den.lacks(&["loose", "some_name"]), &["## some_name: not seen in loose, but it may be there", why]);
    }
    // What only stands in a script is not there for others.
    den.has("loose", "1.0", "", &[("loose/__init__.py", "import sys\nif __name__ != \"__main__\":\n    def kept(): ...\nif sys.platform != \"win32\" and __name__ == \"__main__\":\n    def demo(): ...\n")]);
    has(&den.look(&["loose", "kept"]), &["def kept()"]);
    has(&den.lacks(&["loose", "demo"]), &["## demo: not in loose"]);
    // A class of another package that a class holds is reached through it.
    den.has("loose", "1.0", "", &[("loose/__init__.py", "from far import Kind\n\nclass Holder:\n    kind = Kind\n"), ("far.py", "class Kind: ...\n")]);
    has(&den.look(&["loose", "Holder.kind"]), &["## Holder.kind  from loose import Holder"]);
    // A part that is deleted is not the whole.
    den.has("loose", "1.0", "", &[("loose/__init__.py", "table = [1, 2, 3]\nrest = [1]\ndel table[1], rest\n")]);
    has(&den.look(&["loose", "table"]), &["table = [1, 2, 3]"]);
    has(&den.lacks(&["loose", "rest"]), &["## rest: not in loose"]);
    // One that ends in an error for the rest gives no more than it names.
    den.has("loose", "1.0", "", &[("loose/__init__.py", "def __getattr__(name):\n    if name == \"old\":\n        return 1\n    raise AttributeError(name)\n")]);
    has(&den.lacks(&["loose", "some_name"]), &["## some_name: not in loose"]);
    has(&den.lacks(&["loose", "old"]), &["## old: not seen in loose, but it may be there"]);
    // What is listed is there, however it is made.
    den.has("loose", "1.0", "", &[("loose/__init__.py", "__all__ = [\"made\"]\n")]);
    has(&den.look(&["loose", "made"]), &["## made  from loose import made", "lists it in `__all__`"]);
    // A compiled module has all names in it that it hands out.
    den.has("loose", "1.0", "", &[("loose/__init__.py", "from ._core import *\n"), ("loose/_core.cpython-313-darwin.so", "\0fast_path\0")]);
    has(&den.lacks(&["loose", "fast_path"]), &["may be there", "compiled"]);
}

#[test]
fn a_part_that_cannot_be_parsed_does_not_hide_the_rest() {
    let den = tiny();
    den.has("torn", "1.0", "", &[("torn/__init__.py", "def before(a: int) -> int: ...\n\ndef broken(a: = 3:\n    pass\n\ndef after(b: str) -> str: ...\n\nlazy import json\ntype Pair[T] = tuple[T, T]\n\ndef told[T](one: T) -> t\"x\": ...\n")]);
    has(&den.look(&["torn", "before", "after", "Pair"]), &["def before(a: int) -> int", "def after(b: str) -> str", "type Pair[T] = tuple[T, T]"]);
}

#[test]
fn the_name_that_code_imports_is_accepted_as_well() {
    let den = Den::new("\"Soup-Four\"");
    den.has("Soup-Four", "4.1", "", &[("soup4/__init__.py", "def cook(water: int) -> str: ...\n")]);
    for name in ["Soup-Four", "soup_four", "soup4"] {
        has(&den.look(&[name, "cook"]), &["Soup-Four 4.1", "In code it is called `soup4`", "## cook  from soup4 import cook"]);
    }
    has(&den.lacks(&["soup5"]), &["soup5 is not installed in", "soup4"]);
    den.file("requirements.txt", "absent==1.0  # not there\n");
    has(&den.lacks(&["absent"]), &["absent is asked for here, but not installed"]);
}

#[test]
fn extras_that_are_off_say_how_to_turn_them_on() {
    let den = tiny();
    has(&den.look(&["tiny", "fast"]), &["## fast: an extra, off here, since speedups is not installed. Turn it on with: pip install \"tiny[fast]\""]);
    den.file("uv.lock", "version = 1\n");
    let out = den.look(&["tiny", "extra.tools.hurry"]);
    has(&out, &["from tiny.extra.tools import hurry", "NOT USABLE YET: needs `speedups`, which is not installed. It comes with the extra `fast`: uv add \"tiny[fast]\""]);
    den.has("speedups", "1.2", "", &[("speedups.py", "def hurry(times): ...\n")]);
    hasnt(&den.look(&["tiny", "hurry"]), &["NOT USABLE"]);
    has(&den.look(&["speedups", "hurry"]), &["The project does not ask for it, it only comes along with another package. To use it: uv add speedups", "from speedups import hurry"]);
}

#[test]
fn stubs_go_before_the_code_and_the_code_explains_them() {
    let den = Den::new("\"plain\"");
    den.has("plain", "1.0", "", &[
        ("plain/__init__.py", "from ._impl import run\n"),
        ("plain/__init__.pyi", "from typing import overload\n\n@overload\ndef run(a: int) -> int: ...\n@overload\ndef run(a: str, loud: bool = ...) -> str: ...\n"),
        ("plain/_impl.py", "def run(a, loud=False):\n    \"\"\"Runs it.\n\n    Args:\n        a: What to run.\n    \"\"\"\n    return a\n"),
    ]);
    has(&den.look(&["plain", "run"]), &["def run(a: int) -> int\ndef run(a: str, loud: bool = ...) -> str", "// Runs it", "a // What to run", "code: plain/_impl.py:1"]);
    // Types that come as a package of their own.
    den.has("bare", "3.0", "", &[("bare/__init__.py", "def go(a, b=1): ...\n\ndef more(): ...\n")]);
    den.has("types-bare", "3.0.1", "", &[("bare-stubs/__init__.pyi", "def go(a: int, b: int = 1) -> None: ...\n")]);
    has(&den.look(&["bare", "go", "more"]), &["bare 3.0  (types: types-bare 3.0.1", "def go(a: int, b: int = 1) -> None", "def more()"]);
    // And without what they describe.
    den.has("far-stubs", "1.0", "", &[("far-stubs/__init__.pyi", "def reach(a: int) -> None: ...\n")]);
    has(&den.look(&["far", "reach"]), &["`far` itself is not installed, only its stubs are", "def reach(a: int) -> None"]);
    has(&den.lacks(&["far", "other"]), &["may be there"]);
}

#[test]
fn classes_are_told_by_what_they_are() {
    let den = Den::new("\"kinds\"");
    den.has("kinds", "1.0", "", &[("kinds/__init__.py", "import enum\nimport warnings\nfrom dataclasses import dataclass, field\nfrom typing import NamedTuple, Protocol, TypedDict, NotRequired, TypeAlias\nfrom typing_extensions import deprecated\n\nLimit: TypeAlias = int | None\nMOST = 10\n\n@dataclass\nclass Base:\n    name: str\n\n@dataclass(frozen=True)\nclass Point(Base):\n    \"\"\"A place.\n\n    Attributes:\n        x: From the left.\n    \"\"\"\n    x: int\n    tags: list[str] = field(default_factory=list)\n\nclass Color(enum.Enum):\n    RED = 1\n    \"\"\"As blood.\"\"\"\n    BLUE = 2\n\nclass Options(TypedDict, total=False):\n    size: NotRequired[int]\n\nclass Pair(NamedTuple):\n    left: int\n    right: int = 0\n\nclass Runs(Protocol):\n    async def run(self, options: Options) -> Point: ...\n\n@deprecated(\"Use `new` instead\")\ndef old() -> None: ...\n\ndef older(a=None):\n    warnings.warn(\"older is gone in 2.0\", DeprecationWarning, stacklevel=2)\n\ndef new(color: Color = Color.RED, limit: Limit = MOST) -> None: ...\n")]);
    let out = den.look(&["kinds", "Point", "Color", "Options", "Pair", "Runs", "old", "older"]);
    has(&out, &[
        "// made with: Point(name, x, tags=...)", "# from Base:\n  name: str\n  # its own:\n  x: int // From the left\n  tags: list[str] = field(default_factory=list)",
        "RED = 1 // As blood", "class Options(TypedDict, total=False):\n  size: NotRequired[int]", "// made with: Pair(left, right=...)",
        "class Runs(Protocol):", "async def run(self, options: Options) -> Point", "// comes from: Runs.run(...)", "// goes into: Runs.run(options=)",
        "// deprecated: Use `new` instead", "// deprecated: older is gone in 2.0",
    ]);
    has(&den.look(&["kinds", "new"]), &["def new(color: Color = Color.RED, limit: Limit = MOST) -> None", "Limit = int | None", "class Color(enum.Enum):"]);
    has(&den.look(&["kinds", "Color.RED", "MOST"]), &["RED = 1", "MOST = 10"]);
}

#[test]
fn models_of_other_packages_have_their_fields() {
    let den = Den::new("\"shapes\"");
    den.has("pydantic", "2.0", "", &[("pydantic/__init__.py", "from .main import BaseModel\ndef Field(default=..., *, description=None): ...\n"), ("pydantic/main.py", "class Meta(type):\n    def __new__(mcs, *args):\n        cls = super().__new__(mcs, *args)\n        setattr(cls, \"a\", 1)\n        return cls\n\nclass BaseModel(metaclass=Meta):\n    def model_dump(self) -> dict: ...\n")]);
    den.has("attrs", "2.0", "", &[("attrs/__init__.py", "def define(cls): ...\ndef field(default=None): ...\n")]);
    den.has("shapes", "1.0", "", &[("shapes/__init__.py", "import attrs\nfrom pydantic import BaseModel, Field\n\nclass User(BaseModel):\n    name: str = Field(description=\"What to call them\")\n    age: int = 0\n\n@attrs.define\nclass Box:\n    wide: int\n    high: int = attrs.field(default=1)\n")]);
    has(&den.look(&["shapes", "User", "Box", "User.model_dump"]), &["// made with: User(name, age=...)", "name: str = Field(description=\"What to call them\") // What to call them", "# from BaseModel: model_dump", "// made with: Box(wide, high=...)", "def model_dump(self) -> dict"]);
}

#[test]
fn the_shortest_public_path_is_given() {
    let den = Den::new("\"deep\"");
    den.has("deep", "1.0", "", &[
        ("deep/__init__.py", "from typing import TYPE_CHECKING\nfrom ._make import inner as outer\n\n_places = {\"Lazy\": (\".later.engine\", \"Lazy\"), \"later\": (\"deep\", \"later\")}\n\nif TYPE_CHECKING:\n    from ._make import OnlyTyped\n\ndef __getattr__(name):\n    if name in _places:\n        import importlib\n        module, attr = _places[name]\n        return getattr(importlib.import_module(module, __name__), attr)\n    raise AttributeError(name)\n"),
        ("deep/_make.py", "def inner() -> int: ...\n\nclass OnlyTyped: ...\n"),
        ("deep/later/__init__.py", "from .engine import Engine\n"),
        ("deep/later/engine.py", "class Lazy:\n    def go(self) -> None: ...\n\nclass Engine: ...\n\nclass Engineer: ...\n"),
        ("deep/_hidden.py", "class Hidden: ...\n"),
    ]);
    let out = den.look(&["deep", "outer", "Lazy.go", "Engine", "Engineer", "Hidden", "OnlyTyped"]);
    has(&out, &[
        "## outer  from deep import outer", "## Lazy.go  from deep import Lazy", "## Engine  from deep.later import Engine", "## Engineer  from deep.later.engine import Engineer",
        "from deep._hidden import Hidden: private, so not meant to be used", "only below `if TYPE_CHECKING:`",
    ]);
    // Both ways to write a path lead there.
    for name in ["deep.later.engine.Engine", "later.engine.Engine", "from deep.later import Engine"] {
        has(&den.look(&["deep", name]), &["class Engine:"]);
    }
    has(&den.look(&["deep.later.engine", "Lazy"]), &["class Lazy:"]);
    has(&den.look(&["deep.later.engine"]), &["Engineer"]);
}

#[test]
fn a_module_and_what_is_in_it_may_have_one_name() {
    let den = Den::new("\"twins\"");
    den.has("twins", "1.0", "", &[("twins/__init__.py", "from .parse import parse\n"), ("twins/parse.py", "def parse(text: str) -> dict: ...\n\ndef other() -> int: ...\n")]);
    has(&den.look(&["twins", "twins.parse.other", "parse.parse"]), &["def other() -> int", "def parse(text: str) -> dict"]);
}

#[test]
fn environments_are_found_wherever_they_are() {
    // In a folder above, as a workspace has it.
    let den = tiny();
    den.file("pyproject.toml", "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n");
    den.file("packages/app/pyproject.toml", "[project]\nname = \"app\"\ndependencies = [\"tiny\"]\n");
    let (code, out, _) = den.look_in("packages/app", &["tiny", "get"]);
    assert_eq!(code, 0);
    has(&out, &["def get(url: str, *, client: Client | None = None) -> Response"]);
    hasnt(&out, &["does not ask for it"]);
    // The way it is on Windows.
    let den = Den::new("\"win\"");
    den.has_in("venv/Lib/site-packages", "win", "1.0", "", &[("win.py", "def pane() -> int: ...\n")]);
    std::fs::remove_dir_all(den.repo.path().join(".venv")).unwrap();
    has(&den.look(&["win", "pane"]), &["win 1.0", "def pane() -> int"]);
    // Where a variable says that it is.
    for name in ["VIRTUAL_ENV", "CONDA_PREFIX", "UV_PROJECT_ENVIRONMENT"] {
        let den = Den::new("\"away\"");
        std::fs::remove_dir_all(den.repo.path().join(".venv")).unwrap();
        den.has_in("elsewhere/lib/python3.12/site-packages", "away", "1.0", "", &[("away.py", "def far() -> int: ...\n")]);
        let out = Command::new(env!("CARGO_BIN_EXE_byheart")).env_clear().env("HOME", den.home.path()).env(name, den.repo.path().join("elsewhere")).current_dir(den.repo.path()).args(["look", "away", "far"]).output().unwrap();
        has(&String::from_utf8(out.stdout).unwrap(), &["def far() -> int"]);
    }
}

#[test]
fn what_is_installed_by_a_link_is_read_where_it_is() {
    let den = Den::new("\"mine\", \"yours\"");
    let work = den.file("work/src/mine/__init__.py", "def here() -> int: ...\n");
    let root = work.parent().and_then(Path::parent).unwrap();
    den.has("mine", "0.1", "", &[("__editable__.mine.pth", &format!("{}\n", root.display()))]);
    has(&den.look(&["mine", "here"]), &["mine 0.1", "def here() -> int"]);
    // Some leave only the place of the project behind.
    den.file("other/yours/__init__.py", "def there() -> int: ...\n");
    den.has("yours", "0.2", "", &[]);
    den.file(&format!("{SITE}/yours-0.2.dist-info/direct_url.json"), &format!("{{\"url\": \"file://{}\", \"dir_info\": {{\"editable\": true}}}}", den.repo.path().join("other").display()));
    has(&den.look(&["yours", "there"]), &["yours 0.2", "def there() -> int"]);
}

#[test]
fn packages_may_share_a_name_without_a_file_of_its_own() {
    let den = Den::new("\"cloud-store\", \"cloud-queue\"");
    den.has("cloud-store", "1.0", "", &[("cloud/store/__init__.py", "class Bucket: ...\n")]);
    den.has("cloud-queue", "2.0", "", &[("cloud/queue/__init__.py", "class Topic: ...\n")]);
    has(&den.look(&["cloud-queue", "Topic"]), &["cloud-queue 2.0", "from cloud.queue import Topic"]);
    has(&den.look(&["cloud.store", "Bucket"]), &["cloud-store 1.0", "from cloud.store import Bucket"]);
}

#[test]
fn a_word_in_front_says_which_of_several_is_meant() {
    let den = tiny();
    den.file("node_modules/tiny/package.json", "{\"name\":\"tiny\",\"version\":\"9.0.0\",\"types\":\"index.d.ts\"}");
    den.file("node_modules/tiny/index.d.ts", "export declare function fromNpm(): void;\n");
    // Only this project asks for the one of Python.
    has(&den.look(&["tiny", "get"]), &["tiny 2.1.0", "There is an npm package of this name here, too: byheart look npm:tiny"]);
    has(&den.look(&["npm:tiny", "fromNpm"]), &["tiny 9.0.0", "fromNpm"]);
    den.file("package.json", "{\"dependencies\":{\"tiny\":\"9\"}}");
    has(&den.lacks(&["tiny"]), &["tiny is a Python package and an npm package here. Ask for one of them: byheart look py:tiny, or byheart look npm:tiny"]);
    has(&den.look(&["py:tiny", "get"]), &["tiny 2.1.0", "from tiny import get"]);
    den.file("pyproject.toml", "[project]\nname = \"den\"\ndependencies = []\n");
    has(&den.look(&["tiny", "fromNpm"]), &["tiny 9.0.0", "There is a Python package of this name here, too: byheart look py:tiny"]);
}

#[test]
fn what_leads_back_to_itself_comes_to_an_end() {
    let den = Den::new("\"loops\"");
    den.has("loops", "1.0", "", &[
        ("loops/__init__.py", "from .a import A, value\nfrom .b import *\n"),
        ("loops/a.py", "from .b import A as B, other\n\nclass A(A.Inner, B):\n    def one(self) -> int: ...\n\nvalue = value.next\nmore: other = other.more()\n"),
        ("loops/b.py", "from .a import *\nfrom . import a\n\nclass A(a.A): ...\n\nother = a.more.back\n"),
    ]);
    has(&den.look(&["loops", "A.one"]), &["def one(self) -> int"]);
    let out = den.lacks(&["loops", "A.two", "value.x", "a.more.x", "b.other.x.y", "nothing"]);
    has(&out, &["## A.two: not seen in A, but it may be there", "## value.x: not seen", "## b.other.x.y: not seen"]);
}

fn start(den: &Den) -> String {
    let payload = serde_json::json!({ "hook_event_name": "SessionStart", "source": "startup", "session_id": "s", "cwd": den.repo.path() });
    let out = byheart(den.home.path(), den.repo.path(), &["nudge", "--agent", "claude"], &payload.to_string());
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    answer["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_owned()
}

#[test]
fn a_session_hears_of_the_packages_as_it_starts() {
    let den = tiny();
    den.has("quick", "3.0", "", &[("quick.py", "")]);
    den.has("other", "1.0", "", &[("other.py", "")]);
    den.file("requirements-dev.txt", "quick>=3 ; python_version > \"3.8\"\n-r more.txt\n");
    let out = start(&den);
    has(&out, &["Python packages here: quick 3.0, tiny 2.1.0", "look <package> <names>`", "site-packages"]);
    hasnt(&out, &["other 1.0", "node_modules", "crate"]);
    // Nothing to say where nothing is installed.
    std::fs::remove_dir_all(den.repo.path().join(".venv")).unwrap();
    assert_eq!(start(&den), "");
}

#[test]
fn the_calls_of_the_project_come_with_the_answer() {
    let den = Den::new("\"tiny>=2\"");
    den.has("tiny", "2.0.0", "", &[("tiny/__init__.py", "from .core import Pool\n"), ("tiny/core.py", "class Pool:\n    def take(self, size: int = 1) -> bytes: ...\n")]);
    den.file("app/main.py", "from tiny import Pool\n\npool = Pool()\n\ndef first():\n    return pool.take(size=20)\n");
    den.file("env/pyvenv.cfg", "version = 3.13.1\n");
    den.file("env/lib/other.py", "from tiny import Pool\nPool().take(size=99)\n");
    let told = den.look(&["tiny", "Pool.take"]);
    has(&told, &["## how this project uses it", "// app/main.py:6", "pool.take(size=20)"]);
    hasnt(&told, &["size=99"]);
    has(&den.look(&["tiny"]), &["This project uses it in 1 file, such as app/main.py: Pool"]);
}

#[test]
fn a_wrong_import_is_told_right_after_the_edit() {
    let den = Den::new("\"tiny>=2\"");
    den.has("tiny", "2.0.0", "", &[
        ("tiny/__init__.py", "from .core import Pool\n"),
        ("tiny/core.py", "class Pool: ...\nclass Limits: ...\n"),
        ("tiny/late.py", "def __getattr__(name):\n    return make(name)\n"),
    ]);
    has(&den.told("from tiny import Limits\n"), &["tiny has no `Limits`", "It is in `tiny.core`"]);
    has(&den.told("from tiny import Pools\n"), &["tiny has no `Pools`", "tiny has `Pool`"]);
    has(&den.told("from tiny.pools import Pool\n"), &["there is no module `tiny.pools`"]);
    for fine in [
        "from tiny import Pool, core\nfrom tiny.core import Limits\nfrom tiny.core import __doc__\n",
        "from tiny.late import anything\n",
        "try:\n    from tiny import Limits\nexcept ImportError:\n    from tiny.core import Limits\n",
        "from .tiny import Nothing\nfrom main import helper\n",
    ] {
        assert_eq!(den.told(fine), "", "{fine}");
    }
}

/// A package whose calls can be checked, and some that cannot.
fn calls() -> Den {
    let den = Den::new("\"tiny>=2\"");
    den.has("tiny", "2.0.0", "", &[
        ("tiny/__init__.py", "from .core import Pool, fetch, Point, Pair\nfrom . import odd\ntry:\n    from .core import fast\nexcept ImportError:\n    fast = None\n"),
        (
            "tiny/core.py",
            "import functools\nfrom dataclasses import dataclass, field\nfrom typing import NamedTuple, overload\n\nclass Base:\n    def __init__(self, url, *, timeout=5): ...\n    def send(self, body, retry=False): ...\n\nclass Pool(Base):\n    def get(self, path, *, params=None): ...\n    @property\n    def maker(self): ...\n\n\
@functools.lru_cache\ndef fetch(url, *, headers=None): ...\n\ndef fast(size): ...\n\n@dataclass(frozen=True)\nclass Point:\n    x: int\n    y: int = field(default=0)\n\nclass Pair(NamedTuple):\n    left: int\n    right: int\n",
        ),
        (
            "tiny/odd.py",
            "from .wrap import changed\nfrom .gone import Lost\n\ndef loose(url, **options): ...\n\n@changed\ndef wrapped(url): ...\n\nclass Meta(type): ...\nclass Made(metaclass=Meta):\n    def __init__(self, url): ...\nclass Child(Lost):\n    def __init__(self, url): ...\n\n\
class Shifty:\n    def __init__(self, url):\n        self.send = url.send\n    def send(self, body): ...\n    def __getattr__(self, name): ...\n\nif FAST:\n    def either(a): ...\nelse:\n    def either(b): ...\n\ndef patched(url): ...\npatched = changed(patched)\n",
        ),
        ("tiny/wrap.py", "def changed(of): ...\n"),
    ]);
    den
}

#[test]
fn an_argument_that_nothing_takes_is_told_right_after_the_edit() {
    let den = calls();
    has(&den.told("import tiny\n\ntiny.Pool(\n    'x',\n    time_out=5,\n)\n"), &["These calls do not fit the installed packages", "- tiny.Pool in app/main.py:5: it takes no argument `time_out`. Close: `timeout`"]);
    has(&den.told("from tiny import fetch\nfetch('x', header={})\n"), &["- fetch in app/main.py:2", "Close: `headers`"]);
    has(&den.told("from tiny import fetch as load\nload('x', zzz={})\n"), &["- load in", "It takes `headers`, `url`"]);
    has(&den.told("import tiny.core as c\nc.Point(x=1, z=2)\nc.Pair(left=1, up=2)\n"), &["- c.Point in app/main.py:2: it takes no argument `z`", "- c.Pair in app/main.py:3: it takes no argument `up`"]);
    has(&den.told("from tiny import Pool\n\ndef run():\n    pool = Pool('x')\n    pool.get('/', param={})\n    pool.send(1, retries=True)\n"), &["- pool.get in app/main.py:5: it takes no argument `param`. Close: `params`", "- pool.send in app/main.py:6"]);
    // One of the two that it may be is only there without the package it needs.
    has(&den.told("from tiny import fast\nfast(sizes=1)\n"), &["Close: `size`"]);
    let root = den.repo.path().canonicalize().unwrap();
    log(&log_of(den.home.path(), &root, "one"), &root, 0, &json!({}), &[wrote(&root.join("app/main.py"))]);
    let check = byheart(den.home.path(), &root, &["check"], "");
    assert_eq!(String::from_utf8(check.stdout).unwrap(), "app/main.py:2: fast: it takes no argument `sizes`. Close: `size`\n");
}

#[test]
fn a_call_is_only_told_when_it_is_certain() {
    let den = calls();
    for fine in [
        "from tiny import Pool, fetch, Point\nPool('x', timeout=1)\nfetch(url='x', headers={})\nPoint(x=1, y=2)\npool = Pool(url='x')\npool.get(path='/', params={})\n",
        "from tiny import fetch\nfetch('x', **more)\nfetch('x', zzz=1, **more)\n",
        "from tiny import odd\nodd.loose('x', zzz=1)\nodd.wrapped('x', zzz=1)\nodd.Made('x', zzz=1)\nodd.Child('x', zzz=1)\nodd.either(b=1)\nodd.patched('x', zzz=1)\n",
        "from tiny import odd\nit = odd.Shifty('x')\nit.send(1, zzz=1)\nit.other(zzz=1)\n",
        "from tiny import Pool\npool = Pool('x')\npool.maker(zzz=1)\npool.unknown(zzz=1)\n",
        // The name may be something else by then.
        "from tiny import fetch\nfetch = wrap(fetch)\nfetch('x', zzz=1)\n",
        "from tiny import fetch\n\ndef run(fetch):\n    fetch(zzz=1)\n",
        "from tiny import Pool\npool = Pool('x')\npool = other()\npool.get('/', zzz=1)\n",
        "from tiny import Pool\npool = Pool('x')\npool.get = fake\npool.get('/', zzz=1)\n",
        "from tiny import Pool\npool = Pool('x')\n\ndef run():\n    pool.get('/', zzz=1)\n",
        "from tiny import fetch\nfrom helpers import *\nfetch('x', zzz=1)\n",
        "import tiny\n\ndef test(monkeypatch):\n    monkeypatch.setattr(tiny, 'fetch', fake)\n    tiny.fetch(zzz=1)\n",
        // Whoever writes this knows that it may fail.
        "import pytest\nfrom tiny import fetch\nwith pytest.raises(TypeError):\n    fetch('x', zzz=1)\n",
        "from tiny import fetch\ntry:\n    fetch('x', zzz=1)\nexcept TypeError:\n    fetch('x')\n",
        "import tiny\nif tiny.__version__ < '2':\n    tiny.fetch('x', zzz=1)\n",
        "from tiny import fetch\nfetch('x', zzz=1)  # type: ignore[call-arg]\n",
        "from .tiny import fetch\nfetch('x', zzz=1)\n",
    ] {
        assert_eq!(den.told(fine), "", "{fine}");
    }
}

#[test]
fn a_model_takes_its_fields() {
    let den = Den::new("\"pydantic>=2\"");
    den.has("pydantic", "2.0.0", "", &[
        ("pydantic/__init__.py", "from .main import BaseModel\n"),
        ("pydantic/main.py", "class ModelMetaclass(type): ...\nclass BaseModel(metaclass=ModelMetaclass):\n    def __init__(self, /, **data): ...\n"),
    ]);
    den.has("shop", "1.0.0", "", &[("shop/__init__.py", "from pydantic import BaseModel\n\nclass Item(BaseModel):\n    name: str\n    price: float = Field(alias='cost')\n\nclass Sale(Item):\n    share: int = 0\n\nclass Open(BaseModel):\n    model_config = {'extra': 'allow'}\n    name: str\n")]);
    has(&den.told("from shop import Sale\nSale(name='a', cost=1, shares=2)\n"), &["it takes no argument `shares`. Close: `share`"]);
    for fine in ["from shop import Sale\nSale(name='a', cost=1, share=2)\n", "from shop import Open\nOpen(name='a', zzz=1)\n"] {
        assert_eq!(den.told(fine), "", "{fine}");
    }
}

/// A Python with a few modules, in a folder of its own.
fn python(root: &Path) -> PathBuf {
    let lib = root.join("lib/python3.13");
    for (path, text) in [
        ("os.py", "import sys\n\ndef getcwd() -> str: ...\n"),
        ("asyncio/__init__.py", "import sys\nfrom .tasks import *\n\n__all__ = tasks.__all__\n\nif sys.platform == 'win32':\n    from .windows import *\n    __all__ += windows.__all__\n"),
        ("asyncio/tasks.py", "__all__ = ('gather', 'sleep')\n\ndef gather(*coros_or_futures, return_exceptions=False):\n    \"\"\"Return a future aggregating results.\"\"\"\n\nasync def sleep(delay, result=None):\n    \"\"\"Coroutine that completes after a given time.\"\"\"\n"),
        ("asyncio/windows.py", "__all__ = ('ProactorPolicy',)\n\nclass ProactorPolicy:\n    pass\n"),
        ("signal.py", "import _signal\nfrom enum import IntEnum\n\nIntEnum._convert_('Signals', __name__, lambda name: name.isupper())\n\ndef strsignal(number): ...\n"),
        ("socket.py", "import _socket\nfrom _socket import *\n\ndef create_server(address): ...\n"),
        ("shutil.py", "import sys\n\ndef copy(src, dst, *, follow_symlinks=True): ...\n\nif sys.platform == 'win32':\n    def drives(): ...\n"),
        ("distutils/__init__.py", ""),
    ] {
        write(&lib, path, text);
    }
    write(root, "bin/python3.13", "")
}

#[test]
fn what_comes_with_python_is_read_from_the_python_of_the_environment() {
    let den = tiny();
    let bin = python(&den.repo.path().join("python"));
    den.file(".venv/pyvenv.cfg", &format!("home = {}\nversion = 3.13.1\n", bin.parent().unwrap().display()));
    let said = den.look(&["asyncio", "gather"]);
    for want in ["asyncio of Python 3.13\n", "## gather  from asyncio import gather\nasyncio/tasks.py:3\n", "def gather(*coros_or_futures, return_exceptions=False)"] {
        assert!(said.contains(want), "no `{want}` in\n{said}");
    }
    assert!(den.look(&["asyncio.sleep"]).contains("async def sleep(delay, result=None)"));
    assert!(den.look(&["asyncio"]).contains("functions: gather, sleep"));
    assert!(den.lacks(&["asyncio", "gathr"]).contains("gather"));
    assert!(den.lacks(&["math", "sqrt"]).contains("math comes with Python, but Python 3.13 has no source of it to read"));
    // A name that nobody has is no part of Python.
    assert!(den.lacks(&["nothere"]).contains("nothere is not installed"));

    let told = den.told("from asyncio import gathr, sleep\nfrom asyncio.task import gather\nfrom shutil import copyfiles\nimport shutil\nshutil.copy('a', 'b', follow_symlink=True)\n");
    for want in ["asyncio has no `gathr`. asyncio has `gather`", "there is no module `asyncio.task`. It is in `asyncio.tasks`", "shutil has no `copyfiles`", "it takes no argument `follow_symlink`. Close: `follow_symlinks`"] {
        assert!(told.contains(want), "no `{want}` in\n{told}");
    }
    for right in [
        "from asyncio import gather\nfrom shutil import copy\nfrom os import getcwd\n",
        // Only there on another system.
        "from asyncio import ProactorPolicy\nfrom shutil import drives\nfrom winreg import OpenKey\nfrom distutils.core import setup\n",
        // Made while the program runs, or compiled.
        "from signal import SIGTERM\nfrom socket import AF_INET\nfrom math import sqroot\nfrom time import tme\n",
        // Another version of Python may have it.
        "try:\n    from asyncio import TaskGroup\nexcept ImportError:\n    TaskGroup = None\n",
    ] {
        assert_eq!(den.told(right), "", "{right}");
    }
    // The project may have a module of this name.
    den.file("app/shutil.py", "def copyfiles(): ...\n");
    assert_eq!(den.told("from shutil import copyfiles\n"), "");
}

#[test]
fn without_an_environment_the_python_on_the_path_is_read() {
    let den = Den::new("");
    let bin = python(&den.repo.path().join("python"));
    let look = |repo: &Path, path: &str, name: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_byheart")).env_clear().env("HOME", den.home.path()).env("PATH", path).current_dir(repo).args(["look", name, "gather"]).output().unwrap();
        String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
    };
    let (empty, bin) = (tempfile::tempdir().unwrap(), bin.parent().unwrap().display().to_string());
    // Nothing is started: this one could not even be.
    assert!(look(empty.path(), &bin, "asyncio").contains("there is none to read it from"), "the file has another name");
    write(&den.repo.path().join("python"), "bin/python3", "");
    assert!(look(empty.path(), &bin, "asyncio").starts_with("asyncio of Python 3.13\n"));
    assert!(look(empty.path(), "/nowhere", "asyncio").contains("asyncio comes with Python, and there is none to read it from"));
    // The environment asks for the same version, and does not say where it is.
    assert!(look(den.repo.path(), &bin, "asyncio").starts_with("asyncio of Python 3.13\n"));
    // In a project of another language it is most likely something else.
    write(empty.path(), "package.json", "{}");
    assert!(look(empty.path(), &bin, "asyncio").contains("asyncio is not installed"));
    assert!(look(empty.path(), &bin, "py:asyncio").starts_with("asyncio of Python 3.13\n"));
}
