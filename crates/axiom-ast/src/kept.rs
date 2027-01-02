//! What was read out of the files of a tree, for the next time that somebody asks.

use crate::jvm_calls::Said;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// What was made of each file, with the hash of the text that it was made of. In a tree with
/// 3,000 files that takes as long as a scan, and an edit changes one of them.
pub(crate) struct Kept<T>(RwLock<Arc<ByFile<T>>>);

type ByFile<T> = HashMap<String, (blake3::Hash, T)>;

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self(RwLock::default())
    }
}

impl<T: Clone + Send + Sync> Kept<T> {
    /// What `read` makes of each of these files. It is asked about those that had another text
    /// the last time, or were not there, and what is not among these is forgotten.
    pub fn of<'a>(
        &self,
        files: impl ParallelIterator<Item = (&'a String, &'a str)>,
        read: impl Fn(&str, &str) -> T + Sync,
    ) -> HashMap<String, T> {
        let before = self.0.read().unwrap().clone();
        let now = files.map(|(file, text)| {
            let hash = blake3::hash(text.as_bytes());
            let known = before.get(file).filter(|(of, _)| *of == hash);
            let found = known.map_or_else(|| read(file, text), |(_, found)| found.clone());
            (file.clone(), (hash, found))
        });
        let now: Arc<ByFile<T>> = Arc::new(now.collect());
        *self.0.write().unwrap() = now.clone();
        let found = now.iter().map(|(file, (_, found))| (file, found));
        found
            .map(|(file, found)| (file.clone(), found.clone()))
            .collect()
    }
}

/// All that is kept. It goes by nothing but the name and the text of a file, so one index can
/// have what another one read.
#[derive(Default)]
pub(crate) struct KeptByFile {
    /// What a file of Java says, or nothing when that is too much.
    pub said: Kept<Option<Arc<Said>>>,
    /// The types with an annotation in a file of the JVM, see `annotated` in `loads`.
    pub annotated: Kept<Arc<Vec<(String, bool)>>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_file_is_read_again_when_its_text_is_another_one() {
        let kept = Kept::default();
        let asked = Mutex::new(Vec::new());
        let of = |files: &[(&str, &str)]| {
            let files: Vec<(String, &str)> = files
                .iter()
                .map(|(file, text)| (file.to_string(), *text))
                .collect();
            let found = kept.of(
                files.par_iter().map(|(file, text)| (file, *text)),
                |file, text| {
                    asked.lock().unwrap().push(file.to_string());
                    format!("{file}: {text}")
                },
            );
            let mut found: Vec<String> = found.into_values().collect();
            let mut asked = std::mem::take(&mut *asked.lock().unwrap());
            found.sort();
            asked.sort();
            (found.join(", "), asked.join(", "))
        };
        for (files, found, asked) in [
            (&[("a", "1"), ("b", "1")][..], "a: 1, b: 1", "a, b"),
            (&[("a", "1"), ("b", "1")], "a: 1, b: 1", ""),
            (&[("a", "2"), ("b", "1")], "a: 2, b: 1", "a"),
            // Another file with the same text can have other names in it.
            (&[("a", "2"), ("c", "1")], "a: 2, c: 1", "c"),
            (&[("b", "1")], "b: 1", "b"),
        ] {
            assert_eq!(of(files), (found.to_string(), asked.to_string()));
        }
    }
}
