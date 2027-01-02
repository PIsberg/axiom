//! Which checkout of the repository a call is about.
//!
//! A server goes by the directory it was started in. Its client can move on to a git worktree
//! while it runs, and gives its subagents the same server when each of them has a worktree of
//! its own. What such an agent asked was answered from the main checkout, its writes went into
//! the files there, and the tests that it had run were not those of its own change (#193).
//!
//! So a call can name the directory it is made from, in `workspace`. The checkout around that
//! gets a server of its own in here, with its own index, ledger and lock.

use crate::mcp::{AxiomMcpServer, required_str, workspace_around};
use axiom_ast::real_path;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;

/// Every checkout of one repository that is there.
struct Checkouts {
    /// The one that the others were made from. There is none for a bare repository.
    main: Option<PathBuf>,
    linked: Vec<PathBuf>,
}

/// The top of the checkout that a directory is in.
fn top_of(dir: &Path) -> Option<PathBuf> {
    let dir = real_path(dir);
    let top = dir.ancestors().find(|dir| dir.join(".git").exists())?;
    Some(top.to_path_buf())
}

/// Whether the disk may be asked about a path that a call or a file names. On Windows one can
/// be on another machine, and to look at it logs the user in there. So it has to be on a drive,
/// or on the share that `own` is on, which is one that the user works on.
fn may_be_looked_at(path: &Path, own: &Path) -> bool {
    let place = |path: &Path| match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => None,
            Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
                Some([host, share].map(|part| part.to_ascii_lowercase()))
            }
            _ => Some([prefix.as_os_str().to_ascii_lowercase(), Default::default()]),
        },
        _ => None,
    };
    let there = place(path);
    there.is_none() || there == place(own)
}

/// A path that git wrote into a file, from where it wrote it.
fn said_in(file: &Path, before: &str) -> Option<PathBuf> {
    let text = std::fs::read_to_string(file).ok()?;
    let path = text.trim().strip_prefix(before)?.trim();
    let path = file.parent()?.join(path);
    may_be_looked_at(&path, file).then_some(path)
}

/// Where the checkout of a submodule is, by what git keeps of it. For any other repository that
/// is not written down.
fn checkout_in_config(git_dir: &Path) -> Option<PathBuf> {
    let said = |name: &str| {
        let text = std::fs::read_to_string(git_dir.join(name)).ok()?;
        let mut values = text.lines().filter_map(|line| line.split_once('='));
        let (_, path) = values.find(|(name, _)| name.trim() == "worktree")?;
        let path = git_dir.join(path.trim().trim_matches('"'));
        may_be_looked_at(&path, git_dir).then(|| real_path(&path))
    };
    // The first is where it goes once a worktree has settings of its own.
    ["config.worktree", "config"].into_iter().find_map(said)
}

/// The directory of git that all checkouts of the repository at `top` share, when what git
/// keeps there knows this one too. What `top` says itself is not enough: it can have come with
/// an archive, and name any repository of the machine.
fn shared_by(top: &Path) -> Option<PathBuf> {
    let link = top.join(".git");
    let Some(own) = said_in(&link, "gitdir:") else {
        return Some(link);
    };
    let own = real_path(&own);
    let Some(shared) = said_in(&own.join("commondir"), "") else {
        return (checkout_in_config(&own)? == top).then_some(own);
    };
    let shared = real_path(&shared);
    let back = said_in(&own.join("gitdir"), "")?;
    let is_kept_there = own.parent() == Some(&shared.join("worktrees"));
    (is_kept_there && real_path(&back) == link).then_some(shared)
}

impl Checkouts {
    /// Those of the repository with a checkout at `top`, as git keeps them: a worktree has a
    /// file that leads to its directory in `worktrees` of the main one, and that leads back.
    fn with(top: &Path) -> Self {
        let Some(shared) = shared_by(top) else {
            return Self {
                main: Some(top.to_path_buf()),
                linked: Vec::new(),
            };
        };
        let main = if shared.ends_with(".git") {
            shared.parent().map(Path::to_path_buf)
        } else {
            checkout_in_config(&shared).filter(|main| shared_by(main).as_ref() == Some(&shared))
        };
        let worktrees = shared.join("worktrees");
        let mut linked: Vec<PathBuf> = std::fs::read_dir(&worktrees)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                // A link here leads to what another repository keeps.
                let kept = real_path(&entry.path());
                (kept == worktrees.join(entry.file_name())).then_some(())?;
                let link = said_in(&kept.join("gitdir"), "")?;
                // One that somebody removed by hand is still listed, and something else can be
                // where it was.
                let back = said_in(&link, "gitdir:")?;
                (real_path(&back) == kept).then_some(())?;
                Some(real_path(link.parent()?))
            })
            .collect();
        linked.sort();
        Self { main, linked }
    }

    fn all(&self) -> impl Iterator<Item = &PathBuf> {
        self.main.iter().chain(&self.linked)
    }
}

/// How an answer names a directory.
fn shown(dir: &Path) -> String {
    dir.to_string_lossy().replace('\\', "/")
}

/// The path that a caller means. A shell from Git on Windows has `/c/work` for `C:/work`.
fn meant(path: &str) -> PathBuf {
    let bytes = path.as_bytes();
    let is_drive = bytes.first() == Some(&b'/')
        && bytes.get(1).is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(2).is_none_or(|b| *b == b'/');
    if cfg!(windows) && is_drive {
        return PathBuf::from(format!("{}:/{}", &path[1..2], path.get(3..).unwrap_or("")));
    }
    PathBuf::from(path)
}

/// Whether a call changes files, or says something about them that the caller, or who reads the
/// ledger later, acts on without a look at them.
fn is_sensitive(tool: &str, args: &Value) -> bool {
    match tool {
        "axiom_apply_mutation" => args.get("write_source") == Some(&json!(true)),
        "axiom_run_tests"
        | "axiom_quick_tests"
        | "axiom_affected_tests"
        | "axiom_record_verification"
        | "axiom_attest_commit" => true,
        _ => false,
    }
}

/// Where a call goes.
pub(crate) struct Place {
    /// The server for it, when it is not the one that was asked.
    pub server: Option<Arc<AxiomMcpServer>>,
    /// The checkout, for the answer, when there are several.
    pub named: Option<String>,
}

impl AxiomMcpServer {
    /// What the server's files are about.
    pub(crate) fn workspace(&self) -> PathBuf {
        real_path(self.axiom_dir().parent().unwrap_or(Path::new(".")))
    }

    /// The checkout that a call is about, by its `workspace`, or the answer to one that does not
    /// say it and has to. The same goes for a prompt and a resource, which are no tool.
    pub(crate) fn place_of(&self, tool: &str, args: &Value) -> Result<Place, Value> {
        let workspace = match args.get("workspace") {
            None | Some(Value::Null) => None,
            Some(_) => Some(required_str(args, "workspace").map_err(|e| json!({ "error": e }))?),
        };
        let own = self.workspace();
        let own_top = top_of(&own);
        let checkouts = own_top.as_deref().map(Checkouts::with);
        let all: Vec<&PathBuf> = checkouts.iter().flat_map(Checkouts::all).collect();
        let several = all.len() > 1;
        let here = |dir: &Path| several.then(|| shown(dir));
        let refused = |why: String| {
            let mut answer = json!({ "error": why });
            if several {
                answer["workspaces"] = all.iter().map(|dir| shown(dir)).collect();
            }
            answer
        };

        let Some(workspace) = workspace else {
            let is_main = checkouts.as_ref().and_then(|all| all.main.as_ref()) == own_top.as_ref();
            if several && is_main && is_sensitive(tool, args) {
                return Err(refused(format!(
                    "Nothing was done. This repository has {} checkouts, this server was started in {}, and an agent in another one shares it. Send the call again with workspace set to the directory you work in.",
                    all.len(),
                    shown(&own)
                )));
            }
            return Ok(Place {
                server: None,
                named: here(own_top.as_ref().unwrap_or(&own)),
            });
        };

        let dir = meant(workspace);
        if !dir.is_absolute() {
            return Err(refused(format!(
                "workspace must be an absolute path, got {workspace:?}. This server was started in {}.",
                shown(&own)
            )));
        }
        if !may_be_looked_at(&dir, &own) {
            return Err(refused(format!(
                "{workspace:?} is not on a drive of this machine, and was not looked at. Name the directory by its drive. This server was started in {}.",
                shown(&own)
            )));
        }
        let top = dir.is_dir().then(|| top_of(&dir)).flatten();
        // A submodule, or a repository in this one, is a part of what a scan here reads.
        let is_covered =
            || dir.is_dir() && workspace_around(&real_path(&dir), |above| above == own).is_some();
        if top.is_some() && top == own_top || is_covered() {
            return Ok(Place {
                server: None,
                named: here(own_top.as_ref().unwrap_or(&own)),
            });
        }
        let Some(top) = top.filter(|top| all.contains(&top)) else {
            return Err(refused(format!(
                "{workspace:?} is in no checkout of the repository that this server was started in, {}. Nothing outside of it is read. Start axiom there to ask about it.",
                shown(&own)
            )));
        };

        let mut others = self.others.lock().unwrap();
        // The memory of one is large, and an agent's worktree goes when the agent is done.
        others.retain(|top, _| top.join(".git").exists());
        let server = match others.get(&top) {
            Some(server) => server.clone(),
            None => {
                let server = Self::around(&top).map_err(|e| refused(e.to_string()))?;
                let Some(server) = server else {
                    return Err(refused(format!(
                        "{} is not read by axiom: it has the home directory in it. Run 'axiom scan' there first.",
                        shown(&top)
                    )));
                };
                others.insert(top.clone(), Arc::new(server));
                others[&top].clone()
            }
        };
        Ok(Place {
            server: Some(server),
            named: here(&top),
        })
    }

    /// Put `workspace` into the schema of each tool and the arguments of each prompt. An agent
    /// goes by what it is shown, and a subagent is not shown the instructions of the server.
    pub(crate) fn with_workspace(&self, mut listed: Value) -> Value {
        let about = format!(
            "The directory you work in, as an absolute path. Send it when that is in another git worktree of this repository than {}, where this server was started.",
            shown(&self.workspace())
        );
        for tool in listed["tools"].as_array_mut().into_iter().flatten() {
            tool["inputSchema"]["properties"]["workspace"] =
                json!({ "type": "string", "description": about });
        }
        for prompt in listed["prompts"].as_array_mut().into_iter().flatten() {
            let arguments = prompt["arguments"].as_array_mut();
            arguments.into_iter().for_each(|arguments| {
                arguments
                    .push(json!({ "name": "workspace", "description": about, "required": false }));
            });
        }
        listed
    }
}
