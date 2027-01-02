//! Who in the kept classes can tell that a declaration is another one.
//!
//! It goes by words, those of the source and those of the classes that were made of it. The source
//! has the constants, which a compiler copies and never mentions, and the classes have what is
//! nowhere written, such as the type that a call gives back. Both are far more than there is, and
//! that is the side to be wrong on: a file that is compiled once more costs milliseconds.

use crate::class_file::{ClassFile, Difference, words_of};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A source in one of the outputs.
pub(crate) type Place = (String, String);

#[derive(Default)]
pub(crate) struct Uses {
    words: BTreeMap<Place, BTreeSet<String>>,
    /// Where a type is from, by its whole name.
    from: HashMap<String, Place>,
    /// The types right below one.
    below: HashMap<String, BTreeSet<String>>,
}

impl Uses {
    pub fn add(&mut self, place: &Place, text: &str, classes: &[&ClassFile]) {
        let words = self.words.entry(place.clone()).or_default();
        words_of(text, words);
        for class in classes {
            words.extend(class.words.iter().cloned());
            self.from.insert(class.name.clone(), place.clone());
            for above in class.interfaces.iter().chain([&class.parent]) {
                let below = self.below.entry(above.clone()).or_default();
                below.insert(class.name.clone());
            }
        }
    }

    /// The sources that were compiled with what is different now.
    pub fn of(&self, name: &str, mut difference: Difference) -> BTreeSet<Place> {
        let mut found = BTreeSet::new();
        let mut types = vec![name.to_string()];
        let mut done = BTreeSet::new();
        while let Some(one) = types.pop() {
            for below in self.below.get(&one).into_iter().flatten() {
                if done.insert(below.clone()) {
                    // It has the member by inheritance, and whoever uses it there says its name.
                    let simple = below.rsplit(['/', '$']).next().unwrap_or(below);
                    difference.types.insert(simple.to_string());
                    found.extend(self.from.get(below).cloned());
                    types.push(below.clone());
                }
            }
        }
        let hit = self
            .words
            .iter()
            .filter(|(_, words)| difference.is_for(words));
        found.extend(hit.map(|(place, _)| place.clone()));
        found
    }
}
