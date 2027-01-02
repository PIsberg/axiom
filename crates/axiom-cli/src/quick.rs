//! `axiom quick`: the tests of a Java project without its build, for a first answer.

use axiom_core::{Asked, AxiomMcpServer, Quick};
use serde_json::Value;

/// Answers on stdout. Whether it is good enough to go on is the exit code.
pub fn run(
    server: &AxiomMcpServer,
    asked: &Asked,
    format: &str,
    is_checked: bool,
    is_plan: bool,
) -> anyhow::Result<()> {
    let quick = Quick::of(asked, &server.ast_index).map_err(anyhow::Error::msg)?;
    if is_plan {
        println!("{}", serde_json::to_string_pretty(&quick.plan())?);
        return Ok(());
    }
    let said = quick.run(is_checked).map_err(anyhow::Error::msg)?;
    match format {
        "json" => println!("{}", serde_json::to_string_pretty(&said.answer)?),
        _ => explain(&said.answer),
    }
    let differences = said.compared.iter().map(|one| one.differences.len());
    let differences: usize = differences.sum();
    anyhow::ensure!(
        differences == 0,
        "what was said without the build is not what the build says, in {differences} place(s)"
    );
    anyhow::ensure!(said.is_green, "{}", text(&said.answer["signal"]));
    Ok(())
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn all(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn explain(answer: &Value) {
    println!(
        "{}: {} passed, {} failed, {} skipped.",
        text(&answer["signal"]),
        answer["tests_passed"],
        answer["tests_failed"],
        answer["tests_skipped"]
    );
    for run in all(&answer["runs"]) {
        let place = match text(&run["build"]) {
            "" => String::new(),
            build => format!(" for {build}"),
        };
        match text(&run["ran_by"]) {
            "build" => println!(
                "The build{place} took {} s. It was needed because {}.",
                run["seconds"],
                text(&run["why_the_build"])
            ),
            _ => println!(
                "Without the build{place}, in {} s. The build took {} s.",
                run["seconds"], run["the_build_took"]
            ),
        }
        if let Some(why) = run["next_time_the_build_again"].as_str() {
            println!("It is needed the next time as well: {why}.");
        }
        let compiled: Vec<&str> = all(&run["compiled"]).map(text).collect();
        if !compiled.is_empty() {
            println!("Compiled: {}", compiled.join(", "));
        }
        let not_checked: Vec<&str> = all(&run["not_checked"]).map(text).collect();
        if !not_checked.is_empty() {
            println!(
                "Not checked, and the build does: {}",
                not_checked.join(", ")
            );
        }
    }
    for (place, lines) in answer["does_not_compile"].as_object().into_iter().flatten() {
        println!("\nDoes not compile, {place}:");
        all(lines).for_each(|line| println!("  {}", text(line)));
    }
    for failure in all(&answer["failures"]) {
        println!("\nFailed: {}", text(&failure["test"]));
        text(&failure["why"])
            .lines()
            .for_each(|line| println!("  {line}"));
    }
    for (class, why) in answer["not_run"].as_object().into_iter().flatten() {
        println!("\nNot run: {class}, {}", text(why));
    }
    if let Some(more) = answer["beside_these"].as_str() {
        println!("\nBeside these, {more}.");
    }
    for one in all(&answer["compared_with_the_build"]) {
        println!(
            "\nThe build said it in {} s, and this in {} s.",
            one["build_seconds"], one["quick_seconds"]
        );
        all(&one["differences"]).for_each(|line| println!("  {}", text(line)));
        all(&one["the_build_ended_before"])
            .for_each(|class| println!("  It ended before {}.", text(class)));
    }
    println!("\nA first signal, and no verdict. To confirm it:");
    all(&answer["runs"]).for_each(|run| println!("  {}", text(&run["confirm_with"])));
}
