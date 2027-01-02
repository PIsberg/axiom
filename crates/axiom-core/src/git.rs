//! Asking git, which is a program that may not be there.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut git = Command::new("git");
    git.args(args)
        .current_dir(dir)
        // Set for a hook, and right only in the directory that the hook was started in.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_PREFIX");
    git
}

/// What git answers in `dir`, or what it says is wrong.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = command(dir, args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git did not start, {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(said
        .lines()
        .next()
        .unwrap_or("git gave no reason")
        .to_string())
}

/// A name as a file system may compare it that does not tell all letters apart. NTFS and APFS
/// do not go by case, for which `ı` is an `i` and `ſ` an `s`, and HFS+ does not see marks of
/// no width. What is the same by this can be one file, and what is not can be too: see
/// `Recording::is_not_ours` for the other names that Windows has.
pub fn folded(name: &str) -> String {
    let is_seen = |c: &char| !matches!(c, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}');
    let seen: String = name.chars().filter(is_seen).collect();
    seen.to_uppercase().to_lowercase()
}

/// Why nobody should go by what is kept in `.axiom` by this name, a file or a directory. What is in
/// git came with the code, and whoever sends a change could have sent it, to say that no test runs
/// that or how a JVM is started.
pub(crate) fn is_not_ours(root: &Path, name: &str) -> Result<Option<String>, String> {
    let (directory, kept) = (root.join(".axiom"), root.join(".axiom").join(name));
    for path in [&directory, &kept] {
        match std::fs::symlink_metadata(path) {
            Ok(there) if there.is_symlink() => {
                return Ok(Some(format!("{} is a link", path.display())));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(format!("{} cannot be read: {e}", path.display())),
        }
    }
    // A disk that does not tell letters apart gives it by any spelling, and a submodule
    // has no files here, only itself. Windows also gives a long name a short one, such as
    // AXIOM~1, so whatever is as deep is asked for where it leads.
    let listed = git(root, &["ls-files", "-z"])?;
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let (directory, kept) = (real(&directory), real(&kept));
    let is =
        |there: &Option<PathBuf>, path: &str| there.is_some() && real(&root.join(path)) == *there;
    let mut firsts: HashMap<&str, bool> = HashMap::new();
    let mut listed = listed.split('\0').filter(|path| !path.is_empty());
    let found = listed.find(|path| {
        let mut parts = path.splitn(3, '/');
        let (first, second) = (parts.next().unwrap_or(""), parts.next());
        let is_directory = *firsts
            .entry(first)
            .or_insert_with(|| folded(first) == ".axiom" || is(&directory, first));
        is_directory
            && second.is_none_or(|second| {
                folded(second) == name || is(&kept, &format!("{first}/{second}"))
            })
    });
    Ok(found.map(|path| {
        let ours = format!(".axiom/{name}");
        let other = match path == ours {
            true => String::new(),
            false => format!(" as {}", path.escape_debug()),
        };
        format!("{ours} is in git{other}, so it can say what whoever sent it wants")
    }))
}

/// The bytes of these blobs as they were committed. No filter runs, which could be a program
/// that a repository names.
pub(crate) fn blobs(dir: &Path, ids: &[&str]) -> Result<Vec<Vec<u8>>, String> {
    let mut child = command(dir, &["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("git did not start, {e}"))?;
    let mut stdin = child.stdin.take().ok_or("git takes no input")?;
    let asked = ids.join("\n") + "\n";
    // It answers while it is still being asked, and stops when nobody reads that.
    let asking = std::thread::spawn(move || stdin.write_all(asked.as_bytes()));
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = asking.join();
    let mut rest = out.stdout.as_slice();
    let mut found = Vec::with_capacity(ids.len());
    for id in ids {
        let broken = || format!("git did not give the object {id}");
        let end = rest.iter().position(|b| *b == b'\n').ok_or_else(broken)?;
        let head = String::from_utf8_lossy(&rest[..end]).into_owned();
        let size = head.strip_prefix(&format!("{id} blob "));
        let size: usize = size.and_then(|n| n.parse().ok()).ok_or_else(broken)?;
        rest = &rest[end + 1..];
        found.push(rest.get(..size).ok_or_else(broken)?.to_vec());
        rest = rest.get(size + 1..).ok_or_else(broken)?;
    }
    Ok(found)
}
