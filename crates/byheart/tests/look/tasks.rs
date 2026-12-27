//! A question about what something does, from someone who does not know its name.

use super::crates::parcel;
use super::python::tiny;
use super::{has, shop};

/// The names that an answer gives, the best first.
fn names(said: &str) -> Vec<&str> {
    said.lines().filter(|line| line.contains("  from ") || line.contains("  use ")).filter(|line| !line.starts_with([' ', '#', '/'])).filter_map(|line| line.split("  ").next()).collect()
}

#[test]
fn words_find_what_an_npm_package_does() {
    let shop = shop();
    let said = shop.look(&["put something in the cart"]);
    assert_eq!(names(&said)[0], "Cart.add", "{said}");
    has(&said, &[
        "## put something in the cart: what fits best, by names and doc comments\n",
        "Cart.add  from 'shop'  node_modules/shop/dist/cart.d.ts:26  code: node_modules/shop/dist/cart.js:6\n  add(thing: string, options?: AddOptions): Promise<void>; // Puts one thing in\n",
        "byheart look shop Cart.add\n",
    ]);
    assert!(!said.contains("This is enough to write the code"), "it names what to ask for, and is not all of it\n{said}");
    // What a type has from one that nobody can name is said to be its own.
    let said = shop.look(&["maximum number of things"]);
    has(&said, &["CartOptions.most  from 'shop'"]);
    // What is out of date comes behind what is not.
    let said = shop.look(&["payer of a cart"]);
    let found = names(&said);
    let at = |name: &str| found.iter().position(|one| *one == name).unwrap_or(usize::MAX);
    assert!(at("CartOptions.payer") < at("CartOptions.owner"), "{said}");
    // A path has only its own.
    let (_, said, _) = shop.at("", &["look", "shop/pay", "days to pay in"]);
    assert!(!names(&said).contains(&"Terms.within"), "{said}");
}

#[test]
fn words_and_names_can_be_asked_for_at_once() {
    let said = shop().look(&["total", "pay in some days"]);
    has(&said, &["## total  from 'shop'\n", "## pay in some days: what fits best", "Terms.within  from 'shop'", "This is enough to write the code"]);
}

#[test]
fn words_that_fit_nothing_are_not_answered_with_anything() {
    let (code, said, _) = shop().at("", &["look", "shop", "paint the garage"]);
    assert_eq!(code, Some(1), "{said}");
    assert_eq!(names(&said), Vec::<&str>::new());
    has(&said, &["## paint the garage: nothing here says that it does this", "byheart look shop\n"]);
}

#[test]
fn a_name_that_is_not_there_stays_that_and_gets_a_hint() {
    let shop = shop();
    let (code, said, _) = shop.at("", &["look", "shop", "CartOptions.maximum"]);
    assert_eq!(code, Some(1), "{said}");
    has(&said, &["## CartOptions.maximum: no such member. There are: ", "\n// by what it does: CartOptions.most\n"]);
    let (code, said, _) = shop.at("", &["look", "shop", "paintGarage"]);
    assert_eq!(code, Some(1), "{said}");
    has(&said, &["## paintGarage: not exported by shop"]);
    assert!(!said.contains("by what it does"), "{said}");
}

#[test]
fn words_find_what_a_crate_does() {
    let yard = parcel();
    let said = yard.look(&["parcel", "most things that fit"]);
    has(&said, &["MOST  use parcel::MOST  ", "pub const MOST: usize = 40;"]);
    let said = yard.look(&["parcel", "box with things in it"]);
    assert_eq!(names(&said)[0], "Crate", "{said}");
    has(&said, &["Crate  use parcel::Crate  parcel-core-2.1.0/src/inner/mod.rs:16\n  pub struct Crate<T = String> where T: Clone // A box with things in it\n"]);
    let (code, said, _) = yard.look_in("", &["parcel", "paint the garage"]);
    assert_eq!((code, names(&said)), (1, Vec::new()), "{said}");
}

#[test]
fn words_find_what_a_python_package_does() {
    let den = tiny();
    let said = den.look(&["tiny", "send a get request"]);
    assert_eq!(names(&said)[..2], ["get", "Client.get"], "{said}");
    has(&said, &["get  from tiny import get  tiny/_api.py:3\n  def get(url: str, *, client: Client | None = None) -> Response // Sends a GET with a client of its own\n"]);
    // A class that only others build on is told by one of those.
    let said = den.look(&["tiny", "make a request from a url"]);
    has(&said, &["build  from tiny import "]);
    assert!(!said.contains("BaseClient.build  "), "nobody can import that\n{said}");
    let said = den.look(&["tiny", "how long to wait"]);
    assert_eq!(names(&said)[0], "Timeout", "{said}");
    // An import that was pasted whole is a name as before.
    has(&den.look(&["tiny", "from tiny import Client"]), &["## tiny.Client  from tiny import Client\n"]);
    let (code, said, _) = den.look_in("", &["tiny", "Client.deadline"]);
    assert_eq!(code, 1, "{said}");
    has(&said, &["## Client.deadline: no such member", "\n// by what it does: Client.timeout"]);
}
