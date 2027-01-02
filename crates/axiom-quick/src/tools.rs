//! The programs of Java that ride along in a build, compile and run tests, and who starts them.

use crate::kept::{Store, digest};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

const SOURCES: [(&str, &str); 3] = [
    ("Watch.java", include_str!("java/Watch.java")),
    ("Compiler.java", include_str!("java/Compiler.java")),
    ("Launch.java", include_str!("java/Launch.java")),
];
const MANIFEST: &str = "Premain-Class: axiom.quick.Watch\n";

/// A program of a JDK, by where that is.
pub(crate) fn java_of(home: &str) -> PathBuf {
    let name = if cfg!(windows) { "java.exe" } else { "java" };
    Path::new(home).join("bin").join(name)
}

/// A file for `@`, since a class path is longer than what a command can have.
pub(crate) fn arguments(all: &[String]) -> String {
    let quoted = |one: &String| {
        let one = one.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{}\"\n", one.replace('\n', "\\n"))
    };
    all.iter().map(quoted).collect()
}

/// The jar with all three, made once for a project.
pub(crate) fn jar(root: &Path) -> Result<PathBuf, String> {
    let text: String = SOURCES.iter().map(|(_, text)| *text).collect();
    let above = Store::above(root).join("tools");
    let done = above.join(format!(
        "axiom-quick-{}.jar",
        &digest(text.as_bytes())[..16]
    ));
    if done.is_file() {
        return Ok(done);
    }
    let failed = |e: std::io::Error| format!("{} cannot be written: {e}", done.display());
    std::fs::create_dir_all(&above).map_err(failed)?;
    let scratch = tempfile::tempdir_in(&above).map_err(failed)?;
    for (name, text) in SOURCES {
        std::fs::write(scratch.path().join(name), text).map_err(failed)?;
    }
    std::fs::write(scratch.path().join("manifest.txt"), MANIFEST).map_err(failed)?;
    let java = match std::env::var("JAVA_HOME") {
        Ok(home) if !home.trim().is_empty() => java_of(&home),
        _ => PathBuf::from("java"),
    };
    let compile = "-m jdk.compiler/com.sun.tools.javac.Main --release 11 -encoding UTF-8 -d classes Watch.java Compiler.java Launch.java";
    let pack = "-m jdk.jartool/sun.tools.jar.Main cfm tools.jar manifest.txt -C classes .";
    for arguments in [compile, pack] {
        let mut command = Command::new(&java);
        command
            .args(arguments.split(' '))
            .current_dir(scratch.path());
        // A JVM first says which options it found in the environment.
        let wrong = |said: String| {
            let is_error = |line: &&str| line.to_lowercase().contains("error");
            let line = said.lines().find(is_error).or(said.lines().last());
            format!(
                "{} could not make what watches a build, which takes a JDK of 11 or later: {}",
                java.display(),
                line.unwrap_or("it says nothing").trim()
            )
        };
        let done = axiom_vmm::native::run_with_timeout(command, Duration::from_secs(120))
            .map_err(|e| wrong(e.to_string()))?;
        if !done.succeeded() {
            return Err(wrong(format!("{}{}", done.stdout, done.stderr)));
        }
    }
    // Somebody else can have been faster, and it is the same.
    let packed = scratch.path().join("tools.jar");
    match std::fs::rename(packed, &done) {
        Err(_) if done.is_file() => Ok(done),
        Err(e) => Err(failed(e)),
        Ok(()) => Ok(done),
    }
}

/// A JVM that compiles, which answers one question after the other.
pub(crate) struct Compiler {
    child: Child,
    input: ChildStdin,
    said: Receiver<String>,
    until: Instant,
    scratch: PathBuf,
    asked: usize,
}

impl Drop for Compiler {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Compiler {
    pub fn start(
        home: &str,
        jar: &Path,
        scratch: &Path,
        timeout: Duration,
    ) -> Result<Self, String> {
        let java = java_of(home);
        let mut command = Command::new(&java);
        axiom_vmm::native::confine_environment(&mut command);
        command
            .args(["-XX:TieredStopAtLevel=1", "-XX:+UseSerialGC", "-cp"])
            .arg(jar)
            .arg("axiom.quick.Compiler")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let wrong = |e: std::io::Error| format!("{} did not start: {e}", java.display());
        let mut child = command.spawn().map_err(wrong)?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("a compiler without a pipe".to_string());
        };
        let (send, said) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Some(said) = line.strip_prefix("axiom-quick ")
                    && send.send(said.to_string()).is_err()
                {
                    break;
                }
            }
        });
        let started = Self {
            child,
            input,
            said,
            until: Instant::now() + timeout,
            scratch: scratch.to_path_buf(),
            asked: 0,
        };
        match started.answer()?.as_str() {
            "ready" => Ok(started),
            _ => Err(format!("{home} has no compiler")),
        }
    }

    fn answer(&self) -> Result<String, String> {
        loop {
            match self.said.recv_timeout(Duration::from_millis(50)) {
                Ok(said) => return Ok(said),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("the compiler ended without an answer".to_string());
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if axiom_vmm::native::is_cancelled() {
                return Err("the request it compiled for was cancelled".to_string());
            }
            if Instant::now() >= self.until {
                return Err("the compiler did not answer in time".to_string());
            }
        }
    }

    /// Whether it compiled, and what the compiler said.
    pub fn compile(&mut self, arguments: &[String]) -> Result<(bool, String), String> {
        self.asked += 1;
        let question = self.scratch.join(format!("{}.question", self.asked));
        let failed = |e: std::io::Error| format!("the compiler cannot be asked: {e}");
        std::fs::write(&question, arguments.join("\n")).map_err(failed)?;
        writeln!(self.input, "{}", question.display()).map_err(failed)?;
        self.input.flush().map_err(failed)?;
        let exit = self.answer()?;
        let said = std::fs::read(question.with_extension("question.said")).unwrap_or_default();
        Ok((exit == "0", String::from_utf8_lossy(&said).into_owned()))
    }
}
