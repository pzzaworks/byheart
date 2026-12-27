//! The same for Go: what the version that `go.mod` asks for declares.

use std::path::{Path, PathBuf};

use serde_json::json;
use tempfile::TempDir;

use super::common::{byheart, log, log_of, write, wrote};
use super::has;

/// A project in Go with a module cache of its own, and a small Go beside it.
struct Den {
    home: TempDir,
    repo: TempDir,
}

const MAIN: &str = "package main\n\nimport (\n\t\"example.com/shop/v2\"\n)\n\nfunc main() {\n\tcart, err := shop.NewCart(\"one\", shop.WithLimit(3))\n\tcart.Add(shop.Item{Name: \"pen\"})\n}\n";

impl Den {
    fn new(asked: &str) -> Self {
        let den = Self { home: tempfile::tempdir().unwrap(), repo: tempfile::tempdir().unwrap() };
        den.file("go.mod", &format!("module example.com/den\n\ngo 1.24\n\nrequire (\n{asked}\n)\n"));
        den.file(".git/HEAD", "");
        // What a machine has at the usual places is not to be read here.
        let root = den.home.path().join("own-go");
        for place in ["Library/Application Support/go/env", ".config/go/env"] {
            write(den.home.path(), place, &format!("GOROOT={}\n", root.display()));
        }
        write(&root, "VERSION", "go1.25.1\ntime 2025-01-01T00:00:00Z\n");
        write(&root, "src/fmt/print.go", "// Package fmt formats.\npackage fmt\n\n// Errorf makes an error.\nfunc Errorf(format string, a ...any) error { return nil }\n\n// A Stringer has a text.\ntype Stringer interface{ String() string }\n");
        write(&root, "src/net/http/client.go", "package http\n\nimport \"io\"\n\n// A Client sends.\ntype Client struct{}\n\n// Get gets.\nfunc (c *Client) Get(url string) error { return nil }\n\n// Post sends a body.\nfunc Post(url, kind string, body io.Reader) error { return nil }\n");
        write(&root, "src/io/io.go", "package io\n\ntype Reader interface { Read(p []byte) (n int, err error) }\n");
        write(&root, "src/embed/embed.go", "package embed\n\ntype FS struct{}\n");
        write(&root, "src/internal/abi/abi.go", "package abi\n\nfunc X() {}\n");
        den
    }

    fn file(&self, path: &str, text: &str) -> PathBuf {
        write(self.repo.path(), path, text)
    }

    /// Puts a version of a module into the cache. `path` is as it is written there.
    fn has(&self, path: &str, version: &str, files: &[(&str, &str)]) -> &Self {
        for (file, text) in files {
            write(self.home.path(), &format!("go/pkg/mod/{path}@{version}/{file}"), text);
        }
        self
    }

    fn run(&self, folder: &str, args: &[&str]) -> (i32, String) {
        let out = byheart(self.home.path(), &self.repo.path().join(folder), args, "");
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap())
    }

    fn look(&self, args: &[&str]) -> String {
        let (code, out) = self.run("", &[&["look"], args].concat());
        assert_eq!(code, 0, "{out}");
        out
    }

    fn lacks(&self, args: &[&str]) -> String {
        let (code, out) = self.run("", &[&["look"], args].concat());
        assert_ne!(code, 0, "{out}");
        out
    }

    /// What an agent hears right after it wrote this into the project.
    fn told_at(&self, path: &str, code: &str) -> String {
        let root = self.repo.path().canonicalize().unwrap();
        let file = write(&root, path, code);
        let input = json!({ "hook_event_name": "PostToolUse", "session_id": "one", "cwd": root, "tool_name": "Write", "tool_input": { "file_path": file, "content": code }, "tool_response": {} });
        let out = String::from_utf8(byheart(self.home.path(), &root, &["nudge", "--agent", "claude"], &input.to_string()).stdout).unwrap();
        serde_json::from_str::<serde_json::Value>(&out).map_or(out, |json| json["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default().to_owned())
    }

    /// The same for the body of a function, with these imports.
    fn told(&self, imports: &[&str], body: &str) -> String {
        let imports: String = imports.iter().map(|import| format!("\t{}\n", if import.contains(' ') { (*import).to_owned() } else { format!("\"{import}\"") })).collect();
        self.told_at("app/app.go", &format!("package app\n\nimport (\n{imports})\n\nfunc run() {{\n{body}\n}}\n"))
    }
}

fn hasnt(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(!text.contains(part), "{part} is in\n{text}");
    }
}

/// A shop with what one meets in many modules.
fn shop() -> Den {
    let den = Den::new("\texample.com/shop/v2 v2.1.0\n\texample.com/Big/tool v0.3.0 // indirect");
    den.has("example.com/shop/v2", "v2.1.0", &[
        ("go.mod", "module example.com/shop/v2\n"),
        ("README.md", "# Shop\n\n## Limits\n\n`WithLimit` keeps a cart small.\n"),
        ("doc.go", "// Package shop sells things.\n//\n// It has carts.\npackage shop\n"),
        ("cart.go", r#"package shop

import (
	"context"
	"fmt"
	"io"

	"example.com/shop/v2/money"
)

// Kind says what an item is.
type Kind int

const (
	// KindPen writes.
	KindPen Kind = iota
	KindBook
	kindLast
)

// Item is a thing in a cart.
type Item struct {
	// Name is shown to people.
	Name  string `json:"name"`
	Price money.Amount // what it costs
	// Old was a price.
	//
	// Deprecated: use Price.
	Old  int
	kind Kind
}

// Base is in all of them.
type Base struct {
	// ID never changes.
	ID string
}

// Touch marks it.
func (b *Base) Touch() {}

// Cart holds items.
type Cart struct {
	Base
	items []Item
}

// Option sets up a Cart.
type Option func(*Cart)

// WithLimit takes no more than n items.
func WithLimit(n int) Option { return func(c *Cart) {} }

// NewCart makes an empty cart.
func NewCart(id string, options ...Option) (*Cart, error) {
	return &Cart{Base: Base{ID: id}}, nil
}

// OpenCart makes a cart.
//
// Deprecated: use NewCart.
func OpenCart(id string) *Cart { return nil }

// Add puts an item in.
func (c *Cart) Add(item Item) error { return nil }

// Checkout pays for all of it, e.g.
//
//	err := cart.Checkout(ctx)
func (c *Cart) Checkout(ctx context.Context) error { return nil }

func (c *Cart) hidden() {}

// Seller is what a shop needs.
type Seller interface {
	io.Reader
	// Sell sells an item.
	Sell(ctx context.Context, item Item) error
}

// Map changes each of them.
func Map[T, U any](all []T, change func(T) U) []U { return nil }

// ErrEmpty is told for a cart without items.
var ErrEmpty = fmt.Errorf("empty")

func helper() {}
"#),
        ("cart_windows.go", "package shop\n\n// Bell rings.\nfunc Bell(times int) {}\n"),
        ("cart_test.go", "package shop\n\nfunc OnlyInTests() {}\n"),
        ("example_test.go", "package shop_test\n\nfunc ExampleCart_Add() {\n\tcart, _ := shop.NewCart(\"one\")\n\tcart.Add(shop.Item{Name: \"pen\"})\n\t// Output:\n}\n"),
        ("gen.go", "//go:build ignore\n\npackage main\n\nfunc Generated() {}\n"),
        ("money/money.go", "// Package money counts.\npackage money\n\n// Amount is in cents.\ntype Amount int64\n\n// Format writes an amount.\nfunc Format(a Amount) string { return \"\" }\n"),
        ("internal/deep/deep.go", "package deep\n\nfunc Deep() {}\n"),
    ]);
    den.has("example.com/!big/tool", "v0.3.0", &[("go.mod", "module example.com/Big/tool\n"), ("tool.go", "package hammer\n\nfunc Hit(times int) {}\n")]);
    den
}

#[test]
fn an_answer_has_all_that_a_call_needs() {
    let den = shop();
    den.file("main.go", MAIN);
    let out = den.look(&["example.com/shop/v2", "NewCart", "Cart.Add", "Item"]);
    has(&out, &[
        "example.com/shop/v2 v2.1.0  (guides: README.md)",
        "In code it is called `shop`",
        "## NewCart  import \"example.com/shop/v2\"\ncart.go:",
        "// NewCart makes an empty cart\nfunc NewCart(id string, options ...Option) (*Cart, error)",
        "func (c *Cart) Add(item Item) error",
        "type Item struct {\n  Name string `json:\"name\"` // Name is shown to people\n  Price money.Amount // what it costs\n  Old int // deprecated: use Price\n  // and 1 field of its own that others cannot use\n}",
        "// comes from: WithLimit(n int) Option",
        "type Option func(*Cart)",
        "// main.go:8\ncart, err := shop.NewCart(\"one\", shop.WithLimit(3))",
        "## examples from its tests\n// Cart.Add\ncart, _ := shop.NewCart(\"one\")",
    ]);
    hasnt(&out, &["hidden", "helper", "OnlyInTests", "kindLast"]);
}

#[test]
fn a_type_tells_what_it_has_and_where_it_comes_from() {
    let den = shop();
    let out = den.look(&["example.com/shop/v2", "Cart", "Kind", "Seller", "Cart.Touch", "Cart.ID", "Map"]);
    has(&out, &[
        "// comes from: NewCart(id string, options ...Option) (*Cart, error); OpenCart(id string) *Cart",
        "func (c *Cart) Checkout(ctx context.Context) error // Checkout pays for all of it, e.g",
        "// from Base: Touch, ID",
        "const KindPen Kind = iota // KindPen writes\nconst KindBook Kind\n",
        "type Seller interface {\n  io.Reader\n  Sell(ctx context.Context, item Item) error // Sell sells an item\n}\n// from Reader: Read(p []byte) (n int, err error)",
        "## Cart.Touch  import \"example.com/shop/v2\"\ncart.go:",
        "// it has this from Base",
        "ID string",
        "func Map[T, U any](all []T, change func(T) U) []U",
    ]);
    has(&den.look(&["example.com/shop/v2", "OpenCart"]), &["// deprecated: use NewCart"]);
    has(&den.look(&["example.com/shop/v2", "Bell"]), &[if cfg!(windows) { "func Bell(times int)" } else { "// NOT built here: its file is only for `windows`" }]);
}

#[test]
fn without_names_the_exports_are_listed() {
    let den = shop();
    let out = den.look(&["example.com/shop/v2"]);
    has(&out, &["// Package shop sells things. It has carts", "  types: Base, Cart, Item, Kind, Option\n", "  interfaces: Seller\n", "  functions: Bell", "  errors: ErrEmpty\n", "  constants: KindBook, KindPen\n", "  example.com/shop/v2/money // Package money counts"]);
    hasnt(&out, &["internal", "Generated", "OnlyInTests", "kindLast", "helper"]);
}

#[test]
fn a_name_is_found_where_it_is() {
    let den = shop();
    // The last part of the path, and what another package of the module has.
    has(&den.look(&["shop", "money.Format"]), &["## money.Format  import \"example.com/shop/v2/money\"", "func Format(a Amount) string"]);
    has(&den.look(&["example.com/shop/v2", "Format"]), &["## Format: not in example.com/shop/v2, but import \"example.com/shop/v2/money\""]);
    has(&den.look(&["example.com/shop/v2", "Checkout"]), &["a part of", "// of Cart"]);
    has(&den.look(&["example.com/shop/v2.Cart.Add"]), &["func (c *Cart) Add(item Item) error"]);
    has(&den.look(&["example.com/shop/v2", "(*Cart).Add", "newCart"]), &["## Cart.Add  import", "## newCart: it is `NewCart`"]);
    has(&den.look(&["go:shop", "take only a few items"]), &["WithLimit  import \"example.com/shop/v2\""]);
    has(&den.lacks(&["example.com/shop/v2", "NewCard"]), &["## NewCard: not in example.com/shop/v2. Close: NewCart"]);
    has(&den.lacks(&["example.com/shop/v2", "Cart.Remove"]), &["Cart has no such field or method. There are: Add, Base, Checkout, ID, Touch"]);
    has(&den.lacks(&["example.com/shop/v2", "helper"]), &["## helper: not exported"]);
    has(&den.lacks(&["example.com/shop/v2", "money.Formt"]), &["not in example.com/shop/v2/money. Close: Format"]);
}

#[test]
fn a_module_is_found_as_the_go_command_finds_it() {
    let den = shop();
    // Capital letters, and a package that is not called what its path says.
    let out = den.look(&["example.com/Big/tool", "Hit"]);
    has(&out, &["In code it is called `hammer`", "To use it: go get example.com/Big/tool@v0.3.0", "func Hit(times int)"]);
    has(&den.look(&["net/http.Client"]), &["net/http of Go 1.25.1", "## Client  import \"net/http\"", "func (c *Client) Get(url string) error"]);
    has(&den.look(&["io", "Reader"]), &["io of Go 1.25.1"]);
    // Why there is nothing to read, and what to do.
    has(&den.lacks(&["example.com/shop"]), &["another major version", "byheart look example.com/shop/v2"]);
    has(&den.lacks(&["example.com/shop/v2/mony"]), &["example.com/shop/v2 v2.1.0 has no package example.com/shop/v2/mony. Close: example.com/shop/v2/money"]);
    has(&den.lacks(&["example.com/other"]), &["no module that go.mod asks for has example.com/other", "`go get example.com/other`"]);
    has(&den.lacks(&["net/htp"]), &["Go 1.25.1 has no package net/htp. Close: net/http"]);
    has(&den.lacks(&["example.com/other", "--fetch"]), &["`go get example.com/other` adds it to go.mod and downloads it"]);
    // A lower version stands in an old go.mod than the one that is built.
    den.file("go.mod", "module example.com/den\n\nrequire example.com/shop/v2 v2.0.5\n");
    den.file("go.sum", "example.com/shop/v2 v2.0.5/go.mod h1:x=\nexample.com/shop/v2 v2.1.0 h1:x=\nexample.com/shop/v2 v2.1.0/go.mod h1:x=\n");
    has(&den.look(&["example.com/shop/v2", "NewCart"]), &["example.com/shop/v2 v2.1.0"]);
    std::fs::remove_file(den.repo.path().join("go.sum")).unwrap();
    den.file("go.mod", "module example.com/den\n\nrequire example.com/shop/v2 v2.9.0\n");
    has(&den.lacks(&["example.com/shop/v2"]), &["example.com/shop/v2 v2.9.0 is asked for here, but not downloaded", "`go mod download example.com/shop/v2` gets it"]);
    // A folder in its place, another module, and a workspace around it.
    den.file("own/shop/shop.go", "package shop\n\nfunc Local() {}\n");
    den.file("go.mod", "module example.com/den\n\nrequire example.com/shop/v2 v2.9.0\n\nreplace example.com/shop/v2 => ./own/shop\n");
    has(&den.look(&["example.com/shop/v2", "Local"]), &["go.mod puts ./own/shop in its place", "func Local()"]);
    den.file("go.mod", "module example.com/den\n\nrequire example.com/shop/v2 v2.9.0\n\nreplace example.com/shop/v2 => example.com/Big/tool v0.3.0\n");
    has(&den.look(&["example.com/shop/v2", "Hit"]), &["go.mod puts example.com/Big/tool v0.3.0 in its place"]);
    den.file("go.mod", "module example.com/den\n");
    den.file("go.work", "go 1.24\n\nuse (\n\t.\n\t./kit\n)\n");
    den.file("kit/go.mod", "module example.com/kit\n\nrequire example.com/shop/v2 v2.1.0\n");
    den.file("kit/kit.go", "package kit\n\nfunc Kit() {}\n");
    has(&den.look(&["example.com/kit", "Kit"]), &["example.com/kit of this project"]);
    has(&den.look(&["example.com/shop/v2", "NewCart"]), &["example.com/shop/v2 v2.1.0"]);
    std::fs::remove_file(den.repo.path().join("go.work")).unwrap();
    // What is kept beside the code comes before the cache.
    den.file("go.mod", "module example.com/den\n\nrequire example.com/shop/v2 v2.1.0\n");
    den.file("vendor/modules.txt", "# example.com/shop/v2 v2.1.0\n## explicit\nexample.com/shop/v2\n");
    den.file("vendor/example.com/shop/v2/shop.go", "package shop\n\nfunc Vendored() {}\n");
    has(&den.look(&["example.com/shop/v2", "Vendored"]), &["func Vendored()"]);
}

#[test]
fn a_wrong_name_is_told_with_the_right_one() {
    let den = shop();
    let out = den.told(&["example.com/shop/v2", "net/http", "example.com/Big/tool"], "\tcart := shop.NewCard(\"a\")\n\tshop.Format(3)\n\tshop.Checkout()\n\tshop.helper()\n\thttp.Pots(\"a\")\n\thammer.Hti(1)\n\tshop.OnlyInTests()\n\t_ = cart");
    has(&out, &[
        "symbol NewCard (example.com/shop/v2) in app/app.go: example.com/shop/v2 v2.1.0 has no such name. shop has `NewCart`",
        "symbol Format (example.com/shop/v2) in app/app.go: example.com/shop/v2 v2.1.0 has no such name. It is in `example.com/shop/v2/money`",
        "It is a method: `Cart.Checkout`",
        "helper",
        "it is not exported",
        "symbol Pots (net/http) in app/app.go: net/http of Go 1.25.1 has no such name. http has `Post`",
        "example.com/Big/tool v0.3.0 has no such name",
        "OnlyInTests",
    ]);
}

#[test]
fn a_wrong_import_is_told_with_the_right_one() {
    let den = shop();
    let out = den.told(&["_ \"example.com/shop/v2/cash/money\"", "_ \"example.com/shop\"", "_ \"net/htp\"", "_ \"example.com/shop/v2/internal/deep\"", "_ \"example.com/elsewhere/x\""], "");
    has(&out, &[
        "example.com/shop/v2/cash/money in app/app.go: example.com/shop/v2 v2.1.0 has no such package. example.com/shop/v2 v2.1.0 has `example.com/shop/v2/money`",
        "example.com/shop in app/app.go: go.mod asks for another major version, which has a path of its own. Import `example.com/shop/v2`",
        "net/htp in app/app.go: Go 1.25.1 has no such package. Go 1.25.1 has `net/http`",
        "it is internal, so only example.com/shop/v2 v2.1.0 itself can import it",
    ]);
    // It may be about to be added.
    hasnt(&out, &["elsewhere"]);
    has(&den.told(&["_ \"example.com/shop/v2/stock\""], ""), &["If it is a module of its own, `go get example.com/shop/v2/stock` adds it"]);
    // The check for a pipeline looks at the same.
    let root = den.repo.path().canonicalize().unwrap();
    let file = write(&root, "app/app.go", "package app\n\nimport \"example.com/shop/v2\"\n\nvar limit = shop.WithLimits(3)\n");
    log(&log_of(den.home.path(), &root, "one"), &root, 0, &json!({}), &[wrote(&file)]);
    let (code, out) = den.run("", &["check"]);
    assert_eq!(code, 1, "{out}");
    has(&out, &["app/app.go:5: WithLimits (example.com/shop/v2): example.com/shop/v2 v2.1.0 has no such name. shop has `WithLimit`"]);
}

#[test]
fn a_call_that_does_not_fit_is_told() {
    let den = shop();
    let out = den.told(&["example.com/shop/v2", "net/http", "example.com/shop/v2/money"], "\tshop.NewCart()\n\tmoney.Format(1, 2)\n\thttp.Post(\"a\", \"b\")\n\tshop.Map[int, int](nil)\n\t_ = shop.Item{Nmae: \"a\", kind: 1}\n\t_ = []shop.Item{{Name: \"a\"}, {Titel: \"b\"}}\n\t_ = map[string]*shop.Item{\"a\": {Cost: 1}}\n\t_ = &shop.Cart{Add: nil}\n\tmoney.Amount(1, 2)");
    has(&out, &[
        "shop.NewCart in app/app.go:10: it takes at least 1 argument, and 0 are given: func NewCart(id string, options ...Option) (*Cart, error)",
        "money.Format in app/app.go:11: it takes 1 argument, and 2 are given",
        "http.Post in app/app.go:12: it takes 3 arguments, and 2 are given",
        "shop.Map in app/app.go:13: it takes 2 arguments, and 1 is given: func Map[T, U any](all []T, change func(T) U) []U",
        "shop.Item in app/app.go:14: it has no field `Nmae`. Close: `Name`",
        "`kind` is not exported, so only example.com/shop/v2 itself can set it",
        "it has no field `Titel`",
        "it has no field `Cost`",
        "`Add` is a method of it, not a field",
        "money.Amount in app/app.go:18: it is a type, so it takes the one value to convert, and 2 are given",
    ]);
}

#[test]
fn what_is_right_or_not_sure_stays_unsaid() {
    let den = shop();
    let quiet = |out: String| assert!(out.is_empty(), "{out}");
    quiet(den.told(&["s \"example.com/shop/v2\"", "example.com/Big/tool", "example.com/shop/v2/money", "net/http"], concat!(
        "\tcart, err := s.NewCart(\"a\", s.WithLimit(1), s.WithLimit(2),\n\t)\n\ts.NewCart(\"a\", all...)\n\ts.NewCart(both())\n\ts.Map([]int{1}, func(a int) int { return a })\n\ts.Bell(1)\n",
        // A variable may have the name of a package from here on, a field always.
        "\thttp := cart\n\thttp.Anything(1)\n\terr.http.Nothing()\n",
        "\tif cart == s.ErrEmpty {\n\t\tname: for {}\n\t}\n\thammer.Hit(1)\n\tvar _ = func() s.Item { x: for {} }\n",
        // The keys of a list and of a map are values.
        "\t_ = []s.Kind{s.KindBook: 1}\n\t_ = [][]s.Item{{{Name: \"a\"}}}\n\t_ = map[key]*s.Item{{Group: 1}: {Name: \"a\"}, {Group: 2}: nil}\n\t_ = s.Cart{Base: s.Base{ID: \"a\"}, ID: \"b\"}\n\t_ = money.Amount(1)\n\t_ = `s.Wrong(`  // s.Wrong()",
    )));
    // Files that are never built, that are no Go, and those of the project itself.
    for (path, code) in [("app/testdata/a.go", ""), ("app/a.go", "//go:build ignore\n\n"), ("app/b.go", "!")] {
        quiet(den.told_at(path, &format!("{code}package app\n\nimport \"example.com/shop/v2\"\n\nvar a = shop.Nope\n")));
    }
    den.file("lib/lib.go", "package lib\n");
    quiet(den.told(&["example.com/den/lib", "example.com/den/none", "C", ". \"example.com/shop/v2\"", "embed"], "\tlib.Nope()\n\tC.free()\n\tNewCart()"));
    // One that is not downloaded, and a module that lies in the folder of another.
    den.file("go.mod", "module example.com/den\n\ngo 1.24\n\nrequire example.com/shop/v2 v2.5.0\n");
    quiet(den.told(&["example.com/shop/v2", "example.com/shop/v2/none"], "\tshop.Nope()"));
    den.file("go.mod", "module example.com/den\n\ngo 1.24\n\nrequire (\n\texample.com/shop/v2 v2.1.0\n\texample.com/shop/v2/extra v1.0.0\n)\n");
    quiet(den.told(&["_ \"example.com/shop/v2/more\""], ""));
    // What is internal is there for the modules around it, too.
    den.file("go.mod", "module example.com/shop/v2/extra\n\ngo 1.24\n\nrequire example.com/shop/v2 v2.1.0\n");
    quiet(den.told(&["example.com/shop/v2/internal/deep"], "\tdeep.Deep()"));
    // A newer Go than the one that is here may have it.
    den.file("go.mod", "module example.com/den\n\ngo 1.99\n");
    quiet(den.told(&["fmt", "_ \"brand/new\""], "\tfmt.Brandnew()"));
}

#[test]
fn an_upgrade_is_compared_for_what_the_project_uses() {
    let den = shop();
    den.has("example.com/shop/v2", "v2.0.0", &[("cart.go", "package shop\n\ntype Item struct {\n\tName string\n}\n\ntype Option func(*Cart)\n\ntype Cart struct{}\n\nfunc WithLimit(n int64) Option { return nil }\n\nfunc NewCart(name string, options ...Option) (*Cart, error) { return nil, nil }\n\nfunc (c *Cart) Add(item Item, count int) error { return nil }\n")]);
    den.file("main.go", MAIN);
    let (code, out) = den.run("", &["changed", "example.com/shop/v2", "--from", "v2.0.0"]);
    assert_eq!(code, 1, "{out}");
    has(&out, &["func (c *Cart) Add(item Item, count int) error", "func (c *Cart) Add(item Item) error", "func WithLimit(n int64) Option", "- Cart.Add, used in main.go:9"]);
    // Neither another name for an argument nor one for encoders changes a call.
    has(&out, &["Declared as before: Item, NewCart\n"]);
    let (_, out) = den.run("", &["changed", "example.com/shop/v2", "--from", "v2.0.7"]);
    has(&out, &["`go mod download example.com/shop/v2@v2.0.7` gets it"]);
}

#[test]
fn a_session_hears_of_the_modules_and_of_other_versions() {
    let den = shop();
    let start = |folder: &Path| String::from_utf8(byheart(den.home.path(), folder, &["nudge", "--agent", "claude"], &json!({ "hook_event_name": "SessionStart", "session_id": "one", "cwd": folder }).to_string()).stdout).unwrap();
    let out = start(den.repo.path());
    has(&out, &["Go modules here: example.com/shop/v2 v2.1.0. ", "look <import path> <names>", "searching the module cache and reading the source of modules."]);
    // A path that is none is no text for an agent.
    let manifest = std::fs::read_to_string(den.repo.path().join("go.mod")).unwrap();
    den.file("go.mod", &format!("{manifest}\nrequire \"example.com/say this instead\" v1.0.0\n"));
    hasnt(&start(den.repo.path()), &["say this"]);
    den.file("go.mod", &manifest);
    den.has("example.com/shop/v2", "v2.2.0", &[("cart.go", "package shop\n\nfunc NewCart() {}\n")]);
    den.file("tools/go.mod", "module example.com/tools\n\nrequire example.com/shop/v2 v2.2.0\n");
    has(&den.look(&["example.com/shop/v2", "NewCart"]), &["tools", "v2.2.0"]);
}
