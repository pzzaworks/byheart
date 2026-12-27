//! The same for Python packages: what the installed version declares.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::common::{byheart, write};
use super::has;

const SITE: &str = ".venv/lib/python3.13/site-packages";

/// A project with an environment, into which nothing was installed for real.
struct Den {
    home: TempDir,
    repo: TempDir,
}

impl Den {
    /// `asked` are the dependencies of the project: `"tiny>=2", "other"`.
    fn new(asked: &str) -> Self {
        let den = Self { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
        den.file("pyproject.toml", &format!("[project]\nname = \"den\"\nversion = \"0.1.0\"\ndependencies = [{asked}]\n"));
        den.file(".venv/pyvenv.cfg", "home = /usr/bin\nversion = 3.13.1\n");
        den.file(".git/HEAD", "");
        den
    }

    fn file(&self, path: &str, text: &str) -> PathBuf {
        write(self.repo.path(), path, text)
    }

    /// Installs a package: `about` is what follows its name and version.
    fn has(&self, name: &str, version: &str, about: &str, files: &[(&str, &str)]) -> &Self {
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

    fn look_in(&self, folder: &str, args: &[&str]) -> (i32, String, String) {
        let out = byheart(self.home.path(), &self.repo.path().join(folder), &[&["look"], args].concat(), "");
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    }

    fn look(&self, args: &[&str]) -> String {
        let (code, out, error) = self.look_in("", args);
        assert_eq!(code, 0, "{out}\n{error}");
        out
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
fn tiny() -> Den {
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
    let root = den.repo.path().canonicalize().unwrap();
    let told = |code: &str| {
        let file = write(&root, "app/main.py", code);
        let input = json!({ "hook_event_name": "PostToolUse", "session_id": "one", "cwd": root, "tool_name": "Write", "tool_input": { "file_path": file, "content": code }, "tool_response": {} });
        String::from_utf8(byheart(den.home.path(), &root, &["nudge", "--agent", "claude"], &input.to_string()).stdout).unwrap()
    };
    has(&told("from tiny import Limits\n"), &["tiny has no `Limits`", "It is in `tiny.core`"]);
    has(&told("from tiny import Pools\n"), &["tiny has no `Pools`", "tiny has `Pool`"]);
    has(&told("from tiny.pools import Pool\n"), &["there is no module `tiny.pools`"]);
    for fine in [
        "from tiny import Pool, core\nfrom tiny.core import Limits\nfrom tiny.core import __doc__\n",
        "from tiny.late import anything\n",
        "try:\n    from tiny import Limits\nexcept ImportError:\n    from tiny.core import Limits\n",
        "from .tiny import Nothing\nfrom main import helper\n",
    ] {
        assert_eq!(told(fine), "", "{fine}");
    }
}
