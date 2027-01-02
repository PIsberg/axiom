//! `axiom record`: runs a project's own tests once and keeps which test ran what.
//!
//! The recorder is `record/Ran.java`, compiled by the JDK that the project has and handed to
//! every JVM by `JAVA_TOOL_OPTIONS`, so that no build file has to know about it.

use anyhow::{Context, Result, ensure};
use axiom_core::{Recording, differences, git};
use axiom_quick::reports::{Became, Reports, shell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

const RECORDER: &str = include_str!("record/Ran.java");
const MANIFEST: &str = "Premain-Class: axiom.record.Ran\n\
    Boot-Class-Path: ran.jar\n\
    Can-Retransform-Classes: true\n";

/// A directory of our own, gone when this is.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self> {
        let now = SystemTime::UNIX_EPOCH.elapsed()?.as_nanos();
        let name = format!("axiom-record-{}-{now}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // Not one that is there: what is in it would be run.
        std::fs::create_dir(&path).with_context(|| format!("cannot create {}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn run(path: &Path, test_command: &str) -> Result<()> {
    let asked = |args: &[&str]| git(path, args).map_err(anyhow::Error::msg);
    let root = asked(&["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(root.trim_end_matches(['\r', '\n']));
    let head = || asked(&["rev-parse", "--verify", "HEAD"]).map(|head| head.trim().to_string());
    let at = head().context("there is no commit yet that a recording could be of")?;
    let (changed, new) = differences(&root, &at).map_err(anyhow::Error::msg)?;
    if let Some(file) = changed.iter().chain(&new).next() {
        anyhow::bail!("{file} is not committed, and a recording is of a commit");
    }
    if let Some(why) = Recording::is_not_ours(&root).map_err(anyhow::Error::msg)? {
        anyhow::bail!("{why}, and axiom affected would not go by it");
    }
    let index = axiom_ast::AstIndex::new();
    index.scan_directory(&root)?;

    let scratch = Scratch::new()?;
    let jar = recorder(&scratch.0)?;
    let records = scratch.0.join("records");
    std::fs::create_dir(&records)?;
    let packages: Vec<String> = Recording::packages(&index).into_iter().collect();
    std::fs::write(records.join("packages"), packages.join("\n"))?;

    println!("Recording at {at}:\n  {test_command}\n");
    let agent = format!(
        "\"-javaagent:{}={}|{}\"",
        jar.display(),
        records.display(),
        root.display()
    );
    let options = match std::env::var("JAVA_TOOL_OPTIONS") {
        Ok(theirs) if !theirs.trim().is_empty() => format!("{theirs} {agent}"),
        _ => agent,
    };
    let before = Reports::below(&root);
    let status = shell(test_command)
        .current_dir(path)
        .env("JAVA_TOOL_OPTIONS", options)
        .status()
        .context("the command did not start")?;
    // A test that fails stops early and has not run all that it would.
    let failed: BTreeSet<String> = (before.since(&root).into_iter())
        .filter(|case| case.became == Became::Failed)
        .map(|case| case.class)
        .map(|class| class.split('$').next().unwrap_or_default().to_string())
        .collect();
    ensure!(
        status.success() || !failed.is_empty(),
        "The command failed, {status}, and no report below {} says in which test, so nothing was kept",
        root.display()
    );
    let (changed, _) = differences(&root, &at).map_err(anyhow::Error::msg)?;
    let is_same = head()? == at && changed.is_empty();
    ensure!(
        is_same,
        "The files are not those of {at} any more, so nothing was kept. {}",
        changed.first().map_or("", String::as_str)
    );

    let us = std::process::id();
    let mut ran = Recording::of(&records, us, &index, &root, &at, test_command)
        .map_err(anyhow::Error::msg)?;
    ran.forget(&index, &failed).map_err(|class| {
        anyhow::anyhow!("{class} failed and is in no file here, so nothing was kept")
    })?;
    let (tests, groups) = ran.size();
    ensure!(
        tests > 0,
        "{} JVM(s) ran and no test of this project was seen in them, so nothing was kept",
        ran.processes
    );
    let to = ran.save(&root)?;
    println!(
        "\nSaw {tests} of {} tests run, in {} JVM(s). Kept in {}",
        index.total_tests_count(),
        ran.processes,
        to.display()
    );
    println!(
        "They are told apart in {groups} group(s): what ran in one JVM is charged to all of its tests."
    );
    if !failed.is_empty() {
        let failed: Vec<&str> = failed.iter().map(String::as_str).collect();
        println!(
            "Something failed in {}. Those are taken to be affected by every change.",
            failed.join(", ")
        );
    }
    if groups * 100 < tests {
        println!(
            "A JVM for each test class tells more: -DreuseForks=false for Surefire, forkEvery = 1 for Gradle."
        );
    }
    Ok(())
}

/// Compiles the recorder and packs it.
fn recorder(scratch: &Path) -> Result<PathBuf> {
    std::fs::write(scratch.join("Ran.java"), RECORDER)?;
    std::fs::write(scratch.join("manifest.txt"), MANIFEST)?;
    let java = match std::env::var_os("JAVA_HOME") {
        Some(home) => PathBuf::from(home).join("bin").join("java"),
        None => PathBuf::from("java"),
    };
    let compile: &[&str] = &[
        "jdk.compiler/com.sun.tools.javac.Main",
        "--release",
        "11",
        "-encoding",
        "UTF-8",
        "-d",
        "classes",
        "Ran.java",
    ];
    let pack: &[&str] = &[
        "jdk.jartool/sun.tools.jar.Main",
        "cfm",
        "ran.jar",
        "manifest.txt",
        "-C",
        "classes",
        ".",
    ];
    for args in [compile, pack] {
        let out = Command::new(&java)
            .arg("-m")
            .args(args)
            .current_dir(scratch)
            .stdin(Stdio::null())
            .output()
            .with_context(|| {
                format!(
                    "a JDK of 11 or later is needed, and {} did not start",
                    java.display()
                )
            })?;
        ensure!(
            out.status.success(),
            "a JDK of 11 or later is needed, and {} could not compile the recorder: {}{}",
            java.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(scratch.join("ran.jar"))
}
