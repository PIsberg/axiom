//! The lock of an agent that died is taken over by one of those that wait, and not by two.
//!
//! Each of them looked how old the lock was and then removed the file by its name. The one that
//! came second removed the new lock of the first, and both went on as its holder.

use axiom_ast::IndexLock;
use std::path::Path;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

/// The most that held it at once, of eight that find it dead at the same time.
fn holders_of_a_dead_lock(guarded: &Path) -> usize {
    let left = std::fs::File::create(guarded.with_extension("lock")).unwrap();
    left.set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    drop(left);
    let (holders, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let start = Barrier::new(8);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                start.wait();
                let _lock = IndexLock::acquire(guarded).unwrap();
                let now = holders.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                holders.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    most.into_inner()
}

#[test]
fn only_one_takes_it_over_at_a_time() {
    let dir = std::env::temp_dir().join(format!("axiom-dead-lock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Many at once, since it takes some bad luck.
    let most = std::thread::scope(|scope| {
        let locks = (0..12).map(|lock| {
            let dir = &dir;
            scope.spawn(move || {
                let rounds = (0..12).map(|round| dir.join(format!("{lock}-{round}.json")));
                rounds.map(|guarded| holders_of_a_dead_lock(&guarded)).max()
            })
        });
        let locks: Vec<_> = locks.collect();
        locks.into_iter().map(|lock| lock.join().unwrap()).max()
    });
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(most, Some(Some(1)));
}
