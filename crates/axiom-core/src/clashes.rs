//! Telling agents what they do to each other from one symbol to another.
//!
//! A merge of lines looks at one symbol. That somebody gives a function another parameter
//! while somebody else calls it as it was is no conflict to it, and both are told that their
//! change was written. Nothing is refused here either: to change what others use is often
//! right, and to change them next. What each agent hears, once, is what it cannot know.
//!
//! - Whoever changes a declaration, or takes it away, is told who uses it: `used_elsewhere`.
//! - Whoever wrote something that uses it is told what it is now: `others_changed`. That goes
//!   for what an editor changed as well, since it is found by comparing what is indexed.
//!
//! It is kept in memory, for as long as the server runs, which is one session of an agent.

use crate::mcp::AxiomMcpServer;
use crate::names::{names_in, promised};
use axiom_ast::{AstIndex, Edited};
use axiom_proto::AstNode;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

/// How many symbols an answer names.
const NAMED: usize = 20;
/// In how many files to look for who uses something. What is used in more is known to be.
const LOOKED_AT: usize = 200;

/// What other code can go by in a symbol.
#[derive(Clone, Debug)]
struct Face {
    kind: String,
    /// The declaration without what it does.
    says: String,
    /// For a type whose parts are all in it: the hash of its text, and what that uses.
    parts: Option<(String, Vec<String>)>,
}

impl Face {
    /// None for a test: nothing calls it.
    fn of(node: &AstNode, ext: &str) -> Option<Self> {
        const OF_PARTS: &[&str] = &["enum", "interface", "struct", "trait", "type", "union"];
        let signature = node.signature.as_deref().unwrap_or_default();
        let is_of_parts = OF_PARTS.contains(&node.kind.as_str());
        (node.kind != "test").then(|| Self {
            kind: node.kind.clone(),
            says: promised(signature, &node.kind, ext),
            parts: is_of_parts.then(|| (node.hash.clone(), node.dependencies.clone())),
        })
    }

    fn is_declared_as(&self, other: &Self) -> bool {
        (&self.kind, &self.says) == (&other.kind, &other.says)
    }

    fn is_same(&self, other: &Self) -> bool {
        // The hash has in it what each name in the text was found to mean, and that can be
        // another thing now though the text is the same.
        let reads_the_same = match (&self.parts, &other.parts) {
            (Some((hash, uses)), Some((other_hash, other_uses))) => {
                let last = |uses: &[String]| -> BTreeSet<String> {
                    uses.iter().map(|one| last_name(one).to_string()).collect()
                };
                hash == other_hash || (uses != other_uses && last(uses) == last(other_uses))
            }
            _ => true,
        };
        self.is_declared_as(other) && reads_the_same
    }
}

/// A declaration that is not what it was.
struct Change {
    was: Face,
    now: Option<Face>,
    /// The agent that did it through this server, by the name it gave.
    by: Option<String>,
    /// Where the same declaration came to be since it was gone from here.
    moved_to: Option<String>,
    /// The agents that know.
    told: BTreeSet<String>,
}

/// What an agent wrote to a symbol: hashes of its text before that, if there was one, and
/// after it.
struct Wrote {
    by: String,
    file: String,
    before: Option<u64>,
    after: u64,
}

#[derive(Default)]
pub(crate) struct Clashes {
    /// What changed before the first question is no news to whoever asks it.
    asked: bool,
    changed: BTreeMap<String, Change>,
    /// What was written here and is not in the index yet, where it will look like the change
    /// of somebody else.
    written: BTreeMap<String, Option<Face>>,
    wrote: BTreeMap<String, Wrote>,
    /// Whether there is something to look into before the next answer.
    look: bool,
    /// What was declared before this request read anything again.
    before: Option<BTreeMap<String, AstNode>>,
}

impl Clashes {
    fn note(&mut self, key: &str, was: Option<Face>, now: Option<Face>, by: Option<&str>) {
        if by.is_none() {
            let written = self.written.remove(key);
            let is_that = match (&written, &now) {
                (Some(Some(written)), Some(now)) => written.is_declared_as(now),
                (Some(None), None) => true,
                _ => false,
            };
            if is_that || !self.asked {
                return;
            }
        }
        let by = by.map(str::to_string);
        self.look = true;
        if let Some(known) = self.changed.get_mut(key) {
            // From here on it is about what the last one made of it.
            if known.by != by
                && let Some(before) = known.now.take()
            {
                known.was = before;
            }
            (known.now, known.by) = (now, by);
            known.told.clear();
            if known
                .now
                .as_ref()
                .is_some_and(|now| now.is_same(&known.was))
            {
                self.changed.remove(key);
            }
        } else if let Some(was) = was {
            let change = Change {
                was,
                now,
                by,
                moved_to: None,
                told: BTreeSet::new(),
            };
            self.changed.insert(key.to_string(), change);
        }
    }

    /// These are there now and were not before: what is gone from elsewhere, if it reads the
    /// same.
    fn came(&mut self, new: &BTreeMap<String, Face>) {
        let mut by_name: BTreeMap<&str, Vec<(&String, &Face)>> = BTreeMap::new();
        for (key, face) in new {
            by_name.entry(last_name(key)).or_default().push((key, face));
        }
        for (gone, change) in &mut self.changed {
            if change.now.is_some() {
                continue;
            }
            let named = by_name.get(last_name(gone)).into_iter().flatten();
            let mut same =
                named.filter(|(key, face)| *key != gone && change.was.is_declared_as(face));
            if let Some((key, _)) = same.next() {
                change.moved_to = Some(key.to_string());
            }
        }
    }
}

/// The name that code has for a symbol: the last part of its key, or that of its type for what
/// makes one.
pub(crate) fn last_name(key: &str) -> &str {
    let (of, last) = key.rsplit_once("::").unwrap_or(("", key));
    let last = match last {
        "constructor" | "__init__" if !of.is_empty() => of.rsplit("::").next().unwrap_or(of),
        _ => last,
    };
    // A type of Java goes by its package, and one with no `::` before it is all there is.
    let is_path = last.contains('/');
    last.rsplit(if is_path { '/' } else { '.' })
        .next()
        .unwrap_or(last)
}

/// The key of what a symbol is declared in, when that is not a file.
fn owner(key: &str) -> Option<&str> {
    let (of, _) = key.rsplit_once("::")?;
    let is_file = !of.contains("::")
        && of
            .rsplit_once('.')
            .is_some_and(|(_, ext)| AstIndex::indexed_extensions().any(|known| known == ext));
    (!is_file).then_some(of)
}

fn hash_of(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn extension(file: &str) -> &str {
    file.rsplit_once('.').map_or("", |(_, ext)| ext)
}

/// The lines of a symbol, the names in those that are not in another symbol inside of it, and
/// the names in all of its file.
struct Text {
    lines: String,
    names: BTreeSet<String>,
    names_of_file: Rc<BTreeSet<String>>,
}

/// The text of each of these symbols that is in this file, as it reads now.
fn texts(file: &str, content: &str, keys: &BTreeSet<&str>) -> BTreeMap<String, Text> {
    let ext = extension(file);
    let names_of_file = Rc::new(names_in(content, ext));
    let lines: Vec<&str> = content.lines().collect();
    let mut declared: Vec<(String, std::ops::Range<usize>)> = AstIndex::declared_in(file, content)
        .into_iter()
        .map(|(key, (first, last))| {
            let first = first.saturating_sub(1).min(lines.len());
            (key, first..last.clamp(first, lines.len()))
        })
        .collect();
    // The innermost comes last, and has the line.
    declared.sort_by_key(|(_, at)| std::cmp::Reverse(at.len()));
    let mut whose = vec![usize::MAX; lines.len()];
    for (i, (_, at)) in declared.iter().enumerate() {
        whose[at.clone()].fill(i);
    }
    let mut found: BTreeMap<String, Text> = BTreeMap::new();
    for (i, (key, at)) in declared.into_iter().enumerate() {
        if !keys.contains(key.as_str()) {
            continue;
        }
        let own: Vec<&str> = at
            .clone()
            .filter(|line| whose[*line] == i)
            .map(|line| lines[line])
            .collect();
        let names = names_in(&own.join("\n"), ext);
        let text = lines[at].join("\n");
        // An overload has the same key.
        let one = found.entry(key).or_insert_with(|| Text {
            lines: String::new(),
            names: BTreeSet::new(),
            names_of_file: names_of_file.clone(),
        });
        one.lines.push_str(&text);
        one.names.extend(names);
    }
    found
}

fn described(key: &str, was: &Face, now: Option<&Face>, used_in: Vec<String>) -> Value {
    let mut one = json!({
        "symbol": key,
        "was": was.says,
        "now": now.map(|now| &now.says),
        "used_in": used_in,
    });
    if now.is_some_and(|now| now.says == was.says) {
        one["changed"] = json!("what is in it");
    }
    one
}

impl AxiomMcpServer {
    fn declared_now(&self) -> BTreeMap<String, AstNode> {
        let nodes = self.ast_index.list_symbols().into_iter();
        nodes.map(|node| (node.symbol_path.clone(), node)).collect()
    }

    /// Before the index is brought up to date: keep what there is in it, for `note_changes`.
    pub(crate) fn remember_declared(&self) {
        let mut clashes = self.clashes.lock().unwrap();
        if clashes.asked && clashes.before.is_none() {
            clashes.before = Some(self.declared_now());
        }
    }

    fn face_of(&self, node: &AstNode) -> Option<Face> {
        let file = self.ast_index.file_of_key(&node.symbol_path);
        Face::of(node, extension(file.as_deref().unwrap_or_default()))
    }

    /// Afterwards: remember what is declared otherwise than it was.
    pub(crate) fn note_changes(&self) {
        let mut clashes = self.clashes.lock().unwrap();
        let Some(before) = clashes.before.take() else {
            return;
        };
        let after = self.declared_now();
        for (key, was) in &before {
            let now = after.get(key);
            let is_as_it_was = |now: &AstNode| {
                (&now.hash, &now.signature, &now.kind) == (&was.hash, &was.signature, &was.kind)
            };
            if now.is_some_and(is_as_it_was) {
                continue;
            }
            // A file that is gone has no name to ask for any more. Its keys can say it.
            let ext = extension(key.split("::").next().unwrap_or_default());
            let Some(was) = self.face_of(was).or_else(|| Face::of(was, ext)) else {
                continue;
            };
            let now = now.and_then(|now| self.face_of(now));
            if now.as_ref().is_none_or(|now| !now.is_same(&was)) {
                clashes.note(key, Some(was), now, None);
            }
        }
        // What was gone can be back, here or somewhere else.
        if clashes.changed.is_empty() {
            return;
        }
        let new = after.iter().filter(|(key, _)| !before.contains_key(*key));
        let new: BTreeMap<String, Face> = new
            .filter_map(|(key, node)| Some((key.clone(), self.face_of(node)?)))
            .collect();
        clashes.came(&new);
        for (key, now) in new {
            if clashes.changed.contains_key(&key) {
                clashes.note(&key, None, Some(now), None);
            }
        }
    }

    /// From now on, what others change is news.
    pub(crate) fn was_asked(&self) {
        self.clashes.lock().unwrap().asked = true;
    }

    /// Remember what `agent` wrote to `file`, and say who uses what it changed.
    pub(crate) fn note_written(
        &self,
        file: &str,
        [before, after]: [&str; 2],
        edited: &Edited,
        agent: &str,
    ) -> Option<Value> {
        let ext = extension(file);
        let faces = |nodes: &[AstNode]| -> BTreeMap<String, Face> {
            let faces = nodes.iter();
            faces
                .filter_map(|node| Some((node.symbol_path.clone(), Face::of(node, ext)?)))
                .collect()
        };
        let (was, now) = (faces(&edited.replaced), faces(&edited.declares));
        let written: BTreeSet<&str> = was.keys().chain(now.keys()).map(String::as_str).collect();
        let (texts_before, texts_after) =
            (texts(file, before, &written), texts(file, after, &written));

        let mut changed = Vec::new();
        let mut clashes = self.clashes.lock().unwrap();
        for key in &written {
            let (was, now) = (was.get(*key), now.get(*key));
            clashes.written.insert(key.to_string(), now.cloned());
            if was.zip(now).is_none_or(|(was, now)| !was.is_same(now)) {
                clashes.note(key, was.cloned(), now.cloned(), Some(agent));
                changed.extend(was.map(|was| (*key, was.clone(), now.cloned())));
            }
            let hash = |texts: &BTreeMap<String, Text>| Some(hash_of(&texts.get(*key)?.lines));
            match (hash(&texts_before), hash(&texts_after)) {
                (_, None) => drop(clashes.wrote.remove(*key)),
                // It is in the lines that were written, and reads as it did.
                (before, Some(after)) if before == Some(after) => {}
                (before, Some(after)) => {
                    let (by, file) = (agent.to_string(), file.to_string());
                    let wrote = Wrote {
                        by,
                        file,
                        before,
                        after,
                    };
                    clashes.wrote.insert(key.to_string(), wrote);
                }
            }
        }
        let new = now.iter().filter(|(key, _)| !was.contains_key(*key));
        clashes.came(&new.map(|(key, face)| (key.clone(), face.clone())).collect());
        clashes.look = true;
        drop(clashes);

        let keys: Vec<&str> = changed.iter().map(|(key, ..)| *key).collect();
        let (mut used_in, not_read) = self.users_of(&keys, &written);
        let mut declarations = Vec::new();
        for (key, was, now) in &changed {
            if let Some(mut users) = used_in.remove(key) {
                let count = users.len();
                users.truncate(NAMED);
                let mut one = described(key, was, now.as_ref(), users);
                one["used_in_count"] = json!(count);
                declarations.push(one);
            }
        }
        if declarations.is_empty() {
            return None;
        }
        let count = declarations.len();
        declarations.truncate(NAMED);
        let mut answer = json!({
            "why": "You changed what other code goes by. It is not changed with it: look at what is named in used_in, and change what does not fit any more.",
            "declarations": declarations,
            "count": count,
        });
        if not_read > 0 {
            answer["files_not_read"] = json!(not_read);
        }
        Some(answer)
    }

    /// Whether a text in `file` that is known to use `uses` means the symbol `key`, or did
    /// when that was where it has `moved_to` since.
    fn is_meant(
        &self,
        key: &str,
        moved_to: Option<&str>,
        text: &Text,
        file: &str,
        uses: &[String],
    ) -> bool {
        let last = last_name(key);
        if !text.names.contains(last) {
            return false;
        }
        let owner = owner(key);
        if uses.iter().any(|used| used == key)
            || owner.is_some_and(|owner| text.names_of_file.contains(last_name(owner)))
        {
            return true;
        }
        let named = self.ast_index.symbols_named(&[last.to_string()].into());
        let is_another = |other: &&String| {
            *other != key && last_name(other) == last && Some(other.as_str()) != moved_to
        };
        let others: Vec<&String> = named.iter().filter(is_another).collect();
        let means_another = others.iter().any(|other| uses.contains(other));
        let is_beside = key.split("::").next() == Some(file);
        !means_another && (others.is_empty() || is_beside)
    }

    /// Who uses each of these symbols, other than what was written with them, and how many
    /// files were not read for it.
    fn users_of<'a>(
        &self,
        keys: &[&'a str],
        except: &BTreeSet<&str>,
    ) -> (BTreeMap<&'a str, Vec<String>>, usize) {
        // By file, who may use what there.
        let mut by_file: BTreeMap<String, BTreeMap<String, Vec<&'a str>>> = BTreeMap::new();
        for key in keys.iter().copied() {
            let owner = owner(key);
            let mut names = vec![key, last_name(key)];
            names.extend(owner);
            names.extend(owner.map(last_name));
            let of_it = format!("{key}::");
            for user in self.ast_index.users_of_names(names) {
                if user != key
                    && !user.starts_with(&of_it)
                    && !except.contains(user.as_str())
                    && let Some(file) = self.ast_index.file_of_key(&user)
                {
                    let users = by_file.entry(file).or_default();
                    users.entry(user).or_default().push(key);
                }
            }
        }
        let mut found: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for (file, users) in by_file.iter().take(LOOKED_AT) {
            let Some(content) = self.ast_index.text_of(file) else {
                continue;
            };
            let wanted = users.keys().map(String::as_str).collect();
            for (user, text) in texts(file, &content, &wanted) {
                let node = self.ast_index.get_symbol(&user);
                let uses = node.map(|node| node.dependencies).unwrap_or_default();
                for key in &users[&user] {
                    if self.is_meant(key, None, &text, file, &uses) {
                        found.entry(key).or_default().insert(user.clone());
                    }
                }
            }
        }
        let found = found.into_iter();
        let found = found.map(|(key, users)| (key, users.into_iter().collect()));
        (found.collect(), by_file.len().saturating_sub(LOOKED_AT))
    }

    /// What the agent that is asking has not heard yet: that something which it wrote uses
    /// another declaration now, or is not there any more. `asking` is the name it gave.
    ///
    /// Without one it is taken for the only agent that wrote anything here, if there is only
    /// one. Where agents share a server, only a call with a name on it can tell.
    pub(crate) fn others_changed(&self, asking: Option<&str>) -> Option<Value> {
        let mut clashes = self.clashes.lock().unwrap();
        if !clashes.look || clashes.wrote.is_empty() {
            return None;
        }
        let writers: BTreeSet<&str> = clashes
            .wrote
            .values()
            .map(|wrote| wrote.by.as_str())
            .collect();
        let is_alone = writers.len() == 1;
        let agent = match asking {
            Some(name) if writers.contains(name) => name.to_string(),
            None if is_alone => writers.first()?.to_string(),
            _ => return None,
        };
        clashes.look = !is_alone;
        let Clashes {
            changed,
            wrote: written,
            ..
        } = &mut *clashes;

        let mut by_file: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (key, wrote) in written.iter().filter(|(_, wrote)| wrote.by == agent) {
            by_file.entry(&wrote.file).or_default().insert(key);
        }
        let mut undone = Vec::new();
        let mut wrote = Vec::new();
        for (file, keys) in &by_file {
            let content = self.ast_index.text_of(file).unwrap_or_default();
            let mut texts = texts(file, &content, keys);
            for key in keys {
                let is_undone = |text: &Text| {
                    let (now, wrote) = (hash_of(&text.lines), &written[*key]);
                    now != wrote.after && Some(now) == wrote.before
                };
                match texts.remove(*key) {
                    Some(text) if !is_undone(&text) => {
                        wrote.push((key.to_string(), file.to_string(), text))
                    }
                    _ => undone.push(key.to_string()),
                }
            }
        }

        let mut declarations = Vec::new();
        for (key, change) in changed {
            if change.by.as_ref() == Some(&agent) || change.told.contains(&agent) {
                continue;
            }
            let uses_it = |(user, file, text): &&(String, String, Text)| {
                let node = self.ast_index.get_symbol(user);
                let uses = node.map(|node| node.dependencies).unwrap_or_default();
                user != key && self.is_meant(key, change.moved_to.as_deref(), text, file, &uses)
            };
            let users: Vec<String> = wrote
                .iter()
                .filter(uses_it)
                .map(|(user, ..)| user.clone())
                .collect();
            if !users.is_empty() {
                change.told.insert(agent.clone());
                let mut one = described(key, &change.was, change.now.as_ref(), users);
                if let Some(to) = &change.moved_to {
                    one["moved_to"] = json!(to);
                }
                declarations.push(one);
            }
        }
        for key in &undone {
            written.remove(key);
        }
        if declarations.is_empty() && undone.is_empty() {
            return None;
        }
        let mut why = Vec::new();
        let mut answer = json!({});
        if !declarations.is_empty() {
            why.push("Somebody else changed what code of yours goes by. Look at what is named in used_in, and change what does not fit any more.");
            answer["count"] = json!(declarations.len());
            declarations.truncate(NAMED);
            answer["declarations"] = json!(declarations);
        }
        if !undone.is_empty() {
            why.push("What you wrote to the symbols in undone is not there any more: somebody else's change put them back as they were, or took them away. Read them again before you go on.");
            undone.sort();
            answer["undone"] = json!(undone);
        }
        answer["why"] = json!(why.join(" "));
        Some(answer)
    }
}
