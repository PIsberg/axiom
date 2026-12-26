//! What a Rust file declares.
//!
//! The parser before went by lines and knew `fn`, `struct`, `enum` and `trait`. A
//! constant, a table of functions and a macro were not in the index, so nothing led
//! through them (#136), and a declaration was missed when its line was not laid out
//! the way one usually is.

mod common;

use common::{indexed, kind};

fn declared(text: &str) -> Vec<(String, String)> {
    let index = indexed(&[("a.rs", text)]);
    let keys = index.symbol_paths().into_iter();
    keys.map(|key| {
        let kind = kind(&index, &key).unwrap();
        (key.replace("a.rs::", ""), kind)
    })
    .collect()
}

fn expect(text: &str, expected: &[(&str, &str)]) {
    let found = declared(text);
    let found: Vec<(&str, &str)> = found
        .iter()
        .map(|(n, k)| (n.as_str(), k.as_str()))
        .collect();
    assert_eq!(found, expected, "{text}");
}

#[test]
fn every_item_is_a_symbol() {
    expect(
        "
pub const LIMIT: usize = 5;
static mut COUNT: [u8; 3] = [0; 3];
const _: () = assert!(LIMIT > 1);
pub(crate) type Names<'a> = Vec<&'a str>;
union Bits { a: u32, b: f32 }
macro_rules! gate {
    ($name:ident) => { fn $name() {} struct Never; };
}
struct Unit;
struct Pair(u8, u8);
pub(in crate::a) struct Gate<T: Into<String> = String>
where
    T: Clone,
{
    open: T,
}
enum Kind { Open, Shut { by: u8 } }
trait Opens: Send {
    const DEPTH: usize;
    type Item;
    fn open(&self);
    fn shut(&self) {}
}
extern \"C\" {
    fn far(x: i32) -> i32;
    static FAR: i32;
}
pub extern \"C\" fn near() {}
gate!(made);
",
        &[
            ("Bits", "union"),
            ("COUNT", "static"),
            ("FAR", "static"),
            ("Gate", "struct"),
            ("Kind", "enum"),
            ("LIMIT", "const"),
            ("Names", "type"),
            ("Opens", "trait"),
            ("Opens::DEPTH", "const"),
            ("Opens::open", "function"),
            ("Opens::shut", "function"),
            ("Pair", "struct"),
            ("Unit", "struct"),
            ("far", "function"),
            ("gate", "macro"),
            ("near", "function"),
        ],
    );
}

#[test]
fn a_function_is_found_however_it_is_laid_out() {
    expect(
        "
#[inline] pub(crate) const unsafe extern \"C\" fn a<F: Fn(u8) -> u8, const N: usize>(f: F) -> [u8; N] where F: Copy { [0; N] }
pub fn
b(
    x: u8,
) -> u8
{
    x
}
fn c() {} fn d() {}
async fn e() { let f = async move { 1 }; }
fn r#type() {}
impl<T> Gate<T> { #[must_use] fn g(&self) -> u8 { 1 } const H: u8 = 1; }
impl<'a, T: Into<String>> std::fmt::Display for crate::gate::Gate<'a, T> {
    type Err = u8;
    fn fmt(&self) {}
}
impl Opens for &mut Door {
    fn open(&self) {}
}
impl<T> Opens for [T] { fn shut(&self) {} }
",
        &[
            ("Door::open", "function"),
            ("Gate::H", "const"),
            ("Gate::fmt", "function"),
            ("Gate::g", "function"),
            ("T::shut", "function"),
            ("a", "function"),
            ("b", "function"),
            ("c", "function"),
            ("d", "function"),
            ("e", "function"),
            ("type", "function"),
        ],
    );
}

/// What is around a declaration is in its key, or two of one name would be one symbol.
#[test]
fn what_is_in_something_is_keyed_by_it() {
    expect(
        "
mod windows { pub fn open() {} pub mod deep { pub const X: u8 = 1; } }
mod unix { pub fn open() {} }
mod elsewhere;
fn first() { fn add() {} const MOST: u8 = 1; add(); }
fn second() {
    struct Local;
    impl Local { fn add() {} }
    if true { fn add() {} }
    let x = const { 5 };
}
",
        &[
            ("first", "function"),
            ("first::MOST", "const"),
            ("first::add", "function"),
            ("second", "function"),
            ("second::Local", "struct"),
            ("second::Local::add", "function"),
            ("second::add", "function"),
            ("unix::open", "function"),
            ("windows::deep::X", "const"),
            ("windows::open", "function"),
        ],
    );
}

/// A macro that is given items declares them, and one that is given a text to make code
/// of does not.
#[test]
fn items_in_a_macro_are_items() {
    expect(
        "
thread_local! {
    static SEEN: u8 = const { 1 };
}
lazy_static! { static ref TABLE: Vec<u8> = make(); }
cfg_if! { if #[cfg(unix)] { fn there() {} } }
proptest! {
    #[test]
    fn holds(x in 0..5u8) { assert!(x < 5); }
}
fn derive() -> TokenStream { quote! { fn never() {} struct Never; }.into() }
",
        &[
            ("SEEN", "static"),
            ("TABLE", "static"),
            ("derive", "function"),
            ("holds", "test"),
            ("there", "function"),
        ],
    );
}

/// With a brace missing, what starts at the margin is not in what does not close.
#[test]
fn a_brace_that_is_missing_does_not_take_the_rest_along() {
    expect(
        "
struct Gate;
impl Gate {
    fn open(&self) {
        if true {
    }
}

pub fn after() {}

#[test]
fn checks() {}
",
        &[
            ("Gate", "struct"),
            ("Gate::open", "function"),
            ("after", "function"),
            ("checks", "test"),
        ],
    );
}

#[test]
fn the_hash_of_a_function_covers_its_attributes_and_its_body() {
    let hash = |text: &str| {
        let index = indexed(&[("a.rs", text)]);
        index.get_symbol("a").expect("a").hash
    };
    let plain = hash("#[test]\nfn a() {\n    b();\n}\n");
    assert_eq!(
        plain,
        hash("\n// Moved.\n#[test]\nfn a() {\n    b();\n}\nfn c() {}\n")
    );
    assert_ne!(plain, hash("#[test]\nfn a() {\n    c();\n}\n"));
    assert_ne!(
        plain,
        hash("#[test]\n#[should_panic]\nfn a() {\n    b();\n}\n")
    );
}
