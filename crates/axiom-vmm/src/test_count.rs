//! How many tests a finished command ran, read from what its runner printed.
//!
//! A runner that was asked for a test that does not exist usually exits zero,
//! so an exit code alone cannot tell a pass from a filter with a typo in it.
//!
//! Each format below was captured from the runner itself; the captures are in
//! `tests/test_counts_come_from_the_runner.rs`. One that is not listed has an
//! unknown count, which is reported as unknown and never as none.

/// What one line of output says about the tests that ran.
enum Line {
    Ran(u64),
    /// Skipped tests the runner counted among those it ran.
    Skipped(u64),
    /// Tests ran, and the runner does not say how many.
    Uncounted,
}

/// The number of tests that executed, over every summary in `output`. `None`
/// when no summary was recognised, or when one says tests ran without a number.
///
/// A skipped test did not execute, so a run where every test was skipped is a
/// run of none.
pub fn tests_executed(output: &str) -> Option<u64> {
    let mut seen = false;
    let (mut ran, mut skipped) = (0u64, 0u64);
    let mut go_is_verbose = false;
    for line in output.lines() {
        let line = without_colour(line);
        go_is_verbose |= line.starts_with("=== RUN ");
        match go(&line, go_is_verbose).or_else(|| summary(line.trim())) {
            Some(Line::Ran(n)) => ran = ran.saturating_add(n),
            Some(Line::Skipped(n)) => skipped = skipped.saturating_add(n),
            Some(Line::Uncounted) => return None,
            None => continue,
        }
        seen = true;
    }
    seen.then(|| ran.saturating_sub(skipped))
}

/// `go test` counts nothing. Verbose, it names each test as it finishes;
/// otherwise a package that ran tests differs from one that ran none only by a
/// marker at the end of its line.
fn go(line: &str, verbose: bool) -> Option<Line> {
    if line.ends_with("[no tests to run]") || line.ends_with("[no test files]") {
        return Some(Line::Ran(0));
    }
    if verbose && (line.starts_with("--- PASS: ") || line.starts_with("--- FAIL: ")) {
        return Some(Line::Ran(1));
    }
    if line.starts_with("ok  \t") {
        return Some(if verbose {
            Line::Ran(0)
        } else {
            Line::Uncounted
        });
    }
    None
}

fn summary(line: &str) -> Option<Line> {
    // Maven, and vitest when no file matched.
    if [
        "No tests to run.",
        "Tests are skipped.",
        "No tests were found!!!",
        "No test files found, exiting with code 0",
    ]
    .iter()
    .any(|none| line.ends_with(none))
    {
        return Some(Line::Ran(0));
    }

    // cargo: "test result: ok. 3 passed; 0 failed; 1 ignored; ..."
    if let Some(rest) = line.strip_prefix("test result: ") {
        return executed(rest.split_once(". ")?.1);
    }
    // vitest: "Tests  2 passed | 1 skipped (3)"
    if let Some(rest) = line.strip_prefix("Tests  ") {
        return executed(rest);
    }
    // deno: "ok | 2 passed | 0 failed (21ms)"
    if let Some(rest) = line
        .strip_prefix("ok | ")
        .or_else(|| line.strip_prefix("FAILED | "))
    {
        return executed(rest);
    }
    // node: "ℹ pass 2", or "# pass 2" from its TAP reporter
    if let Some(rest) = line.strip_prefix("ℹ ").or_else(|| line.strip_prefix("# ")) {
        let count = rest
            .strip_prefix("pass ")
            .or_else(|| rest.strip_prefix("fail "))?;
        return count.parse().ok().map(Line::Ran);
    }
    // unittest: "Ran 2 tests in 0.001s", then "OK (skipped=1)"
    if let Some(rest) = line.strip_prefix("Ran ") {
        let (count, rest) = rest.split_once(' ')?;
        return rest
            .starts_with("test")
            .then(|| count.parse().ok().map(Line::Ran))?;
    }
    if line.starts_with("OK (") || line.starts_with("FAILED (") {
        let count = line.split_once("skipped=")?.1;
        return leading_number(count).map(Line::Skipped);
    }
    // ctest: "100% tests passed out of 2", with a clause between in older ones
    if line.contains("% tests passed") {
        return line.rsplit_once(" out of ")?.1.parse().ok().map(Line::Ran);
    }
    // Maven: "[INFO] Tests run: 9, Failures: 0, Errors: 0, Skipped: 1". The
    // same line with a time on it is one class, counted again in the total.
    if let Some((_, rest)) = line.split_once("Tests run: ") {
        if rest.contains("Time elapsed") {
            return None;
        }
        let ran = leading_number(rest)?;
        let skipped = rest
            .split_once("Skipped: ")
            .and_then(|(_, n)| leading_number(n));
        return Some(Line::Ran(ran.saturating_sub(skipped.unwrap_or(0))));
    }
    pytest(line.trim_matches(|c| c == '=' || c == ' '))
}

/// "1 passed, 1 skipped in 0.79s", "2 deselected in 0.59s", "no tests ran in 0.01s"
fn pytest(line: &str) -> Option<Line> {
    let (counts, time) = line.rsplit_once(" in ")?;
    let seconds = time.split(' ').next()?.strip_suffix('s')?;
    seconds.parse::<f64>().ok()?;
    if counts == "no tests ran" {
        return Some(Line::Ran(0));
    }
    executed(counts)
}

/// The tests that ran, from a list such as "2 passed, 1 skipped". `None` when
/// it does not begin with a count, as such a list does.
fn executed(counts: &str) -> Option<Line> {
    let mut entries = counts.split([',', ';', '|']).map(|entry| {
        let (n, what) = entry.trim().split_once(' ')?;
        Some((n.parse::<u64>().ok()?, what.split(' ').next()?))
    });
    let first = entries.next()??;
    let ran = std::iter::once(first)
        .chain(entries.flatten())
        .filter(|(_, what)| matches!(*what, "passed" | "failed" | "xfailed" | "xpassed"))
        .map(|(n, _)| n)
        .fold(0, u64::saturating_add);
    Some(Line::Ran(ran))
}

fn leading_number(text: &str) -> Option<u64> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    text[..end].parse().ok()
}

/// The line without its terminal colour codes.
fn without_colour(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    let mut rest = line;
    while let Some((before, code)) = rest.split_once("\x1b[") {
        plain.push_str(before);
        rest = code
            .find(|c: char| c.is_ascii_alphabetic())
            .map_or("", |end| &code[end + 1..]);
    }
    plain.push_str(rest);
    plain
}
