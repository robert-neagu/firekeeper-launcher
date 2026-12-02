//! The exit decision on made-up process trees: no processes are started.

#![allow(clippy::unwrap_used, missing_docs)]

use firekeeper_launcher::tree::{ProcessInfo, ProcessTree, Remaining, WINE_HELPERS};

/// A process: `pid`, started at `start`, with `parent`, called `name`.
fn p(pid: u32, start: u64, parent: Option<u32>, name: &str, marker: bool) -> ProcessInfo {
    ProcessInfo {
        pid,
        start_time: start,
        parent,
        name: name.to_owned(),
        command: None,
        has_marker: marker,
    }
}

fn left(game: usize, helpers: usize) -> Remaining {
    Remaining { game, helpers }
}

/// A Proton launch: `proton` (1) starts the game (3) and Wine's services.
fn proton_running() -> Vec<ProcessInfo> {
    vec![
        p(1, 100, Some(0), "python3", true),
        p(2, 101, Some(1), "wineserver", true),
        p(3, 102, Some(1), "Game.exe", true),
        p(4, 102, Some(1), "services.exe", true),
        p(5, 103, Some(4), "winedevice.exe", true),
        p(6, 103, Some(4), "winedevice.exe", true),
        p(7, 103, Some(4), "plugplay.exe", true),
        p(8, 103, Some(4), "svchost.exe", true),
        p(9, 103, Some(4), "rpcss.exe", true),
        p(10, 104, Some(1), "explorer.exe", true),
        p(99, 50, Some(0), "bash", false),
    ]
}

#[test]
fn the_game_runs_while_its_own_process_does() {
    let mut tree = ProcessTree::new(WINE_HELPERS);
    let running = proton_running();
    tree.add_root(&running, 1);
    assert_eq!(tree.update(&running), left(2, 8));
}

#[test]
fn lingering_wine_helpers_do_not_keep_the_game_running() {
    let mut tree = ProcessTree::new(WINE_HELPERS);
    let running = proton_running();
    tree.add_root(&running, 1);
    tree.update(&running);
    // The game and `proton` have exited; Wine's services linger, now
    // re-parented to init.
    let after: Vec<ProcessInfo> = running
        .into_iter()
        .filter(|p| p.pid != 1 && p.pid != 3)
        .map(|mut p| {
            if p.parent == Some(1) {
                p.parent = Some(0);
            }
            p
        })
        .collect();
    assert_eq!(tree.update(&after), left(0, 8));
}

#[test]
fn only_wineserver_left_counts_as_exited() {
    let mut tree = ProcessTree::new(WINE_HELPERS);
    let running = proton_running();
    tree.add_root(&running, 1);
    tree.update(&running);
    let after = vec![p(2, 101, Some(0), "wineserver", true)];
    assert_eq!(tree.update(&after), left(0, 1));
}

#[test]
fn a_game_child_of_a_helper_still_counts() {
    // explorer.exe starting the game (a shortcut, for example) does not make
    // the game a helper.
    let mut tree = ProcessTree::new(WINE_HELPERS);
    let procs = vec![
        p(1, 100, Some(0), "wine", true),
        p(2, 101, Some(1), "explorer.exe", true),
        p(3, 102, Some(2), "Game.exe", false),
    ];
    tree.add_root(&procs, 1);
    assert_eq!(tree.update(&procs[1..]), left(1, 1));
}

#[test]
fn names_cut_to_15_characters_and_windows_commands_are_recognised() {
    let tree = ProcessTree::new(WINE_HELPERS);
    // Linux shows `winemenubuilder.exe` as `winemenubuilde`… cut to 15.
    assert!(tree.is_helper(&p(1, 1, None, "winemenubuilder", true)));
    assert!(tree.is_helper(&p(1, 1, None, "WineDevice.EXE", true)));
    let mut by_command = p(1, 1, None, "wine64-preloader", true);
    by_command.command = Some("services.exe".into());
    assert!(tree.is_helper(&by_command));
    // Shorter names must match exactly.
    assert!(!tree.is_helper(&p(1, 1, None, "wine", true)));
    assert!(!tree.is_helper(&p(1, 1, None, "explorer", true)));
    assert!(!tree.is_helper(&p(1, 1, None, "Game.exe", true)));
}

#[test]
fn without_a_helper_list_every_process_counts() {
    // Windows: a process called explorer.exe in the game's tree counts.
    let mut tree = ProcessTree::new(&[]);
    let procs = vec![
        p(1, 100, Some(0), "launcher.exe", true),
        p(2, 101, Some(1), "explorer.exe", true),
    ];
    tree.add_root(&procs, 1);
    tree.update(&procs);
    assert_eq!(tree.update(&procs[1..]), left(1, 0));
}

#[test]
fn a_reused_process_id_is_not_the_game() {
    let mut tree = ProcessTree::new(WINE_HELPERS);
    let procs = vec![
        p(1, 100, Some(0), "launcher", true),
        p(2, 101, Some(1), "game", false),
    ];
    tree.add_root(&procs, 1);
    assert_eq!(tree.update(&procs), left(2, 0));
    // Both exit; a new, unrelated process gets ID 2.
    let later = vec![p(2, 500, Some(0), "game", false)];
    assert_eq!(tree.update(&later), left(0, 0));
}

#[test]
fn a_child_that_lost_the_marker_is_kept_after_its_parent_exits() {
    let mut tree = ProcessTree::new(WINE_HELPERS);
    let procs = vec![
        p(1, 100, Some(0), "launcher", true),
        p(2, 101, Some(1), "game", false),
    ];
    tree.add_root(&procs, 1);
    tree.update(&procs);
    // The launcher exits; the game, without the marker, is re-parented.
    let later = vec![p(2, 101, Some(0), "game", false)];
    assert_eq!(tree.update(&later), left(1, 0));
}

#[test]
fn unrelated_helpers_are_not_counted_at_all() {
    // Another prefix's wineserver, without this launch's marker and not in
    // its tree, is neither game nor helper.
    let mut tree = ProcessTree::new(WINE_HELPERS);
    let procs = vec![
        p(1, 100, Some(0), "Game.exe", true),
        p(50, 10, Some(0), "wineserver", false),
    ];
    tree.add_root(&procs, 1);
    assert_eq!(tree.update(&procs), left(1, 0));
}
