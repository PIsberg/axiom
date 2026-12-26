//! `axiom demo` ends with a table, and half of it was fixed text: "5,000 tests (Full suite)",
//! "99.98% pruned", and a speedup worked out from ten minutes that nobody had measured
//! (#143). It also attested its fixture in the ledger of the workspace it was started in,
//! where a record cannot be taken out again.

use std::process::Command;

#[test]
fn the_demo_prints_what_it_measured_and_leaves_the_workspace_alone() {
    let dir = std::env::temp_dir().join(format!("axiom-demo-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the workspace");
    std::fs::write(dir.join("a.py"), "def mine(): pass\n").expect("write");
    let axiom = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_axiom"))
            .current_dir(&dir)
            .args(args)
            .env_remove("AXIOM_SIGNING_KEY")
            .env_remove("AXIOM_SIGNING_KEY_FILE")
            .output()
            .expect("run axiom")
    };
    let listing = || {
        let entries = std::fs::read_dir(dir.join(".axiom")).expect("list");
        let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name()).collect();
        names.sort();
        let index = std::fs::read(dir.join(".axiom/index.json")).expect("the index");
        (names, index)
    };
    assert!(axiom(&["scan", "--path", "."]).status.success());
    let before = listing();

    let out = axiom(&["demo"]);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert!(listing() == before, "the demo wrote in the workspace");

    for claimed in [
        "5,000", "99.98", "GitHub", "FASTER", "ZERO", "Ed25519", "Hermetic",
    ] {
        assert!(
            !said.contains(claimed),
            "{claimed} was not measured: {said}"
        );
    }
    // The fixture has two tests, and both reach the symbol.
    assert!(said.contains("2 of 2 tests"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}
