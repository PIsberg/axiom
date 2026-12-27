//! What the names in a function mean that are its own, block by block.
//!
//! `x` can be one thing in a block and another after it. A reader that takes the type of
//! a value from where it is declared has to know which of them a use means, or it leads
//! to the method of another type and misses the one that is called.

use std::collections::HashMap;
use std::hash::Hash;

/// The names of a function. `V` is what is known of a value, and `K` what a block is.
pub(crate) struct Locals<V, K> {
    pub(crate) values: Vec<V>,
    /// Where each value is in the list above.
    known: HashMap<V, usize>,
    /// Which value each name is, if any that is known, and the innermost last.
    names: HashMap<String, Vec<Option<usize>>>,
    /// Those around the place that is read. The first has the parameters.
    blocks: Vec<Block<V, K>>,
    /// The parameters of a function in this one, by the brace that opens its body.
    pub(crate) closures: HashMap<usize, Vec<(String, Option<V>)>>,
}

struct Block<V, K> {
    kind: K,
    names: Vec<String>,
    /// Those that the statement declares which is read. They mean what they did
    /// until it is over.
    waiting: Vec<(String, Option<V>)>,
}

impl<V: Clone + Eq + Hash, K: Copy> Locals<V, K> {
    pub(crate) fn of(given: Vec<(String, Option<V>)>, kind: K) -> Self {
        let mut locals = Self {
            values: Vec::new(),
            known: HashMap::new(),
            names: HashMap::new(),
            blocks: Vec::new(),
            closures: HashMap::new(),
        };
        locals.open(kind);
        locals.take(given);
        locals
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        self.names.get(name).is_some_and(|all| !all.is_empty())
    }

    /// The value that `name` is here, when it is known.
    pub(crate) fn value_of(&self, name: &str) -> Option<&V> {
        let place = self.names.get(name)?.last().copied().flatten()?;
        self.values.get(place)
    }

    /// Where a value is in the list, which it is added to.
    pub(crate) fn place_of(&mut self, value: V) -> usize {
        let next = self.values.len();
        let place = *self.known.entry(value.clone()).or_insert(next);
        if place == next {
            self.values.push(value);
        }
        place
    }

    pub(crate) fn take(&mut self, given: Vec<(String, Option<V>)>) {
        for (name, value) in given {
            let place = value.map(|value| self.place_of(value));
            if let Some(block) = self.blocks.last_mut() {
                block.names.push(name.clone());
            }
            self.names.entry(name).or_default().push(place);
        }
    }

    /// Declare `name` from the end of this statement on.
    pub(crate) fn wait(&mut self, name: String, value: Option<V>) {
        if let Some(block) = self.blocks.last_mut() {
            block.waiting.push((name, value));
        }
    }

    /// The statement is over, so what it declares is there.
    pub(crate) fn settle(&mut self) {
        let waiting = self.blocks.last_mut().map(|block| &mut block.waiting);
        let waiting = waiting.map(std::mem::take).unwrap_or_default();
        self.take(waiting);
    }

    pub(crate) fn kind(&self) -> K {
        self.blocks.last().expect("the first is never closed").kind
    }

    pub(crate) fn open(&mut self, kind: K) {
        self.blocks.push(Block {
            kind,
            names: Vec::new(),
            waiting: Vec::new(),
        });
    }

    /// Forget what the innermost block has.
    pub(crate) fn clear(&mut self) {
        let names = self.blocks.last_mut().map(|block| &mut block.names);
        for name in names.map(std::mem::take).unwrap_or_default() {
            if let Some(all) = self.names.get_mut(&name) {
                all.pop();
            }
        }
    }

    /// Whether there was one to close.
    pub(crate) fn close(&mut self) -> bool {
        let is_inner = self.blocks.len() > 1;
        if is_inner {
            self.clear();
            self.blocks.pop();
        }
        is_inner
    }
}
