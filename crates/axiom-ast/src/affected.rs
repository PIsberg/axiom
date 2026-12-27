//! Which tests a change can make fail.
//!
//! `compute_blast_radius` answers for one symbol and stops at a depth, which is right for
//! what to run first and wrong for what may be left out. This follows every edge there is.

use crate::AstIndex;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

impl AstIndex {
    /// Every test that something leads to from one of these symbols, however far away.
    pub fn tests_reaching<'a>(
        &self,
        symbols: impl IntoIterator<Item = &'a str>,
    ) -> BTreeSet<String> {
        let rev = self.reverse_deps.read().unwrap();
        let nodes = self.nodes.read().unwrap();

        let is_test = |key: &str| nodes.get(key).is_some_and(|node| node.kind == "test");
        let mut met: HashSet<Arc<str>> = HashSet::new();
        let mut waiting: Vec<Arc<str>> = Vec::new();
        for symbol in symbols {
            let owner = symbol.split_once("::").map(|(owner, _)| owner);
            let owner = owner.filter(|owner| nodes.contains_key(*owner));
            let names = Self::names_of(symbol).into_iter().chain(owner);
            waiting.extend(names.map(Arc::from));
        }
        // Whether anything uses a name. Every method of a Java class goes by the name of the
        // class, and what uses that is only to be gone through once.
        let mut used: HashMap<String, bool> = HashMap::new();
        while let Some(name) = waiting.pop() {
            if met.contains(&name) {
                continue;
            }
            let mut leads_on = false;
            // Nobody calls a test by its title.
            let is_titled = nodes.get(&*name).is_some_and(Self::is_titled);
            let names = Self::names_of(&name).into_iter().map(str::to_string);
            // Whoever has all that this has, and whoever names it.
            let whole = [format!("{name}::")].into_iter();
            for key in whole.chain(names.filter(|_| !is_titled)) {
                if let Some(is_used) = used.get(&key) {
                    leads_on |= is_used;
                    continue;
                }
                let users = self.users_of(&key, &rev);
                leads_on |= !users.is_empty();
                used.insert(key, !users.is_empty());
                waiting.extend(users);
            }
            // A member that nobody names is called from outside, by a base class or by its
            // name in a string. Whoever uses the type can run it.
            if !leads_on
                && nodes.contains_key(&*name)
                && !is_test(&name)
                && let Some((owner, _)) = name.rsplit_once("::")
                && nodes.contains_key(owner)
            {
                waiting.push(owner.into());
            }
            met.insert(name);
        }

        let mut tests: BTreeSet<String> = met
            .iter()
            .filter(|name| is_test(name))
            .map(|name| name.to_string())
            .collect();
        // A class that is a test stands for each test in it.
        let methods = nodes.iter().filter(|(key, node)| {
            let class = key.split_once("::").map(|(class, _)| class);
            node.kind == "test" && class.is_some_and(|class| tests.contains(class))
        });
        let methods: Vec<String> = methods.map(|(key, _)| key.clone()).collect();
        tests.extend(methods);
        tests
    }
}
