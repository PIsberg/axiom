//! `axiom affected`: what a run of the tests can leave out after a change.

use axiom_core::{Affected, Recorded};
use std::path::Path;

/// How many of a list are shown. `--format json` has more.
const SHOWN: usize = 15;

/// Answers on stdout. That everything has to be run is an answer too, and no error.
pub fn print(path: &Path, since: &str, format: &str) -> anyhow::Result<()> {
    let found = Affected::since(path, since).map_err(anyhow::Error::msg)?;
    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&found.answer())?),
        "commands" => {
            // What has no command would be left out without a word.
            anyhow::ensure!(
                found.by_hand.is_empty(),
                "{} test(s) have to be run and there is no command for them, such as {}",
                found.by_hand.len(),
                found.by_hand[0]
            );
            found
                .commands
                .iter()
                .for_each(|command| println!("{command}"));
        }
        _ => explain(&found),
    }
    Ok(())
}

fn explain(found: &Affected) {
    let since = found.since.get(..12).unwrap_or(&found.since);
    if found.files.is_empty() {
        println!("Nothing changed since {since}.");
        return;
    }
    println!(
        "{} file(s) and {} symbol(s) changed since {since}.",
        found.files.len(),
        found.symbols.len()
    );
    if found.reasons.is_empty() {
        println!(
            "{} of {} tests can fail because of that.",
            found.tests.len(),
            found.total
        );
        list("", found.tests.iter());
    } else {
        println!("All {} tests have to be run:", found.total);
        list("", found.reasons.iter());
        println!(
            "{} of them are known to be reached. They are worth running first.",
            found.tests.len()
        );
    }
    match &found.recorded {
        Some(Recorded::Used {
            at,
            left_out,
            added,
        }) => println!(
            "\nIn the run recorded at {}, {left_out} more did not run it, though the code leads there. {added} of these ran or read it, and the code does not say so.",
            at.get(..12).unwrap_or(at)
        ),
        Some(Recorded::NotUsed(why)) => println!("\nThe recording was not used: {why}."),
        None => {}
    }
    if !found.untested.is_empty() {
        list("Changed, and no test leads to it:", found.untested.iter());
    }
    if !found.unread.is_empty() {
        list(
            "Changed, and taken for something no test reads:",
            found.unread.iter(),
        );
    }
    if !found.commands.is_empty() {
        println!("\nTo run:");
        found
            .commands
            .iter()
            .for_each(|command| println!("  {command}"));
    }
    if !found.by_hand.is_empty() {
        list(
            "To run as well, by a command that is not known here:",
            found.by_hand.iter(),
        );
        found
            .why_by_hand
            .iter()
            .for_each(|why| println!("  ({why})"));
    }
}

fn list<'a>(title: &str, all: impl ExactSizeIterator<Item = &'a String>) {
    if !title.is_empty() {
        println!("\n{title}");
    }
    let more = all.len().saturating_sub(SHOWN);
    all.take(SHOWN).for_each(|one| println!("  {one}"));
    if more > 0 {
        println!("  ... and {more} more");
    }
}
