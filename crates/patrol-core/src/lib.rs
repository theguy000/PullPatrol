//! PullPatrol without its window: GitHub, local clones, warning signs, reviewers, triage and claimed issues.

pub mod agent;
pub mod diff;
pub mod gh;
pub mod idle;
pub mod media;
pub mod mirror;
pub mod patrol;
pub mod overlap;
pub mod post;
pub mod proc;
pub mod queue;
pub mod review;
pub mod river;
pub mod rules;
pub mod spend;
pub mod store;
pub mod storage;
pub mod talk;
pub mod team;
pub mod triage;
pub mod tripwire;
pub mod update;
pub mod watch;
pub mod work;

pub use ghost_core;
pub use patrol::{News, Patrol};

/// Removes everything PullPatrol keeps on this computer: its folder, and its keys in Windows Credential Manager.
pub fn forget() {
    let s = ghost_core::config::Settings::load();
    for id in &s.connected {
        let _ = s.service(id).map(|x| s.set_key(&x, ""));
    }
    let dir = ghost_core::util::home();
    // Only its own folder, whatever the variable for another place says.
    if dir.join("settings.json").is_file() || dir.join("patrol.json").is_file() {
        let _ = std::fs::remove_dir_all(dir);
    }
}
