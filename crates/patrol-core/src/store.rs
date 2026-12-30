//! What PullPatrol remembers: repositories, choices, and one file for each review, triage and claimed issue.

use crate::gh::Repo;
use crate::review::{Review, State};
use crate::talk::Talk;
use crate::triage::Triage;
use crate::work::{Stage, Work};
use ghost_core::config::write_atomic;
use ghost_core::util::home;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Choices {
    /// Models as "service:model". Empty for the one chosen for everything.
    pub review_model: String,
    pub work_model: String,
    /// How many reviews and how many agents may run at the same time.
    pub reviews: usize,
    pub agents: usize,
    /// The three reviewers look at an agent's work before the user does.
    pub self_review: bool,
    /// Blockers they confirm go back to the agent once.
    pub send_back: bool,
    /// What the claim dialog starts with.
    pub assign: bool,
    pub tell_issue: bool,
    /// A line under what is posted that says an AI helped.
    pub signature: bool,
    /// Show pictures from descriptions to a model that can see.
    pub pictures: bool,
    /// The language of the reports. Empty for English.
    pub language: String,
    /// What the AI may cost in a calendar month, in dollars. 0 for no limit.
    pub limit: f64,
    /// Minutes between two looks at GitHub. 0 for only when asked.
    pub watch: u32,
    /// A Windows notification when something is finished or an agent has a question.
    pub notify: bool,
    /// Look by itself whether there is a newer version, and how many minutes lie between two looks.
    pub updates: bool,
    pub update_minutes: u32,
    /// How much of the drive PullPatrol may use, in gigabytes. 0 for no limit.
    pub space: u32,
    /// The merge dialog starts with deleting the branch.
    pub drop_branch: bool,
    /// A review waits while the project's own checks run, and doesn't start if they fail.
    pub wait_checks: bool,
    /// Run claimed issues in River Pilot threads instead of the built-in agent.
    pub use_river_pilot: bool,
}

/// What the user has set for one repository.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Own {
    /// Goes into every review, every look into an issue, and every agent's task.
    pub instructions: String,
    /// New pull requests are reviewed without a click.
    pub auto: bool,
    /// When that was switched on. What is older waits for a click.
    pub since: i64,
}

impl Default for Choices {
    fn default() -> Self {
        Self { review_model: String::new(), work_model: String::new(), reviews: 2, agents: 2, self_review: true, send_back: true, assign: true, tell_issue: false, signature: false, pictures: true, language: String::new(), limit: 0.0, watch: 5, notify: true, updates: true, update_minutes: 5, space: 5, drop_branch: true, wait_checks: true, use_river_pilot: false }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Book {
    pub repos: Vec<Repo>,
    /// The one that is open.
    pub open: String,
    pub choices: Choices,
    /// By repository name.
    pub own: BTreeMap<String, Own>,
    /// What was put out of the inbox, with its state at that time.
    pub aside: BTreeMap<String, String>,
    /// The teams this computer belongs to.
    pub rooms: Vec<crate::team::Room>,
    /// A made-up name for this computer, so that two of the same account can be told apart.
    pub device: String,
    /// How old this file is. Version 0.1.0 wrote none.
    pub since: u32,
}

fn file() -> PathBuf {
    home().join("patrol.json")
}

fn read<T: DeserializeOwned>(p: PathBuf) -> Option<T> {
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

fn all<T: DeserializeOwned>(folder: &str) -> Vec<T> {
    std::fs::read_dir(home().join(folder)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).filter_map(read).collect()
}

fn write<T: Serialize>(folder: &str, id: &str, v: &T) -> anyhow::Result<()> {
    let d = home().join(folder);
    std::fs::create_dir_all(&d)?;
    write_atomic(&d.join(format!("{id}.json")), &serde_json::to_vec(v)?)
}

impl Book {
    pub fn load() -> Self {
        read(file()).unwrap_or_else(|| {
            if file().exists() {
                // Kept, so that nothing is lost for good.
                let _ = std::fs::copy(file(), home().join("patrol.broken.json"));
            }
            Self::default()
        }).renewed()
    }
    /// Version 0.1.0 said "an AI helped" by itself. From then on it's said only when somebody chooses it.
    fn renewed(mut self) -> Self {
        if self.since == 0 {
            (self.since, self.choices.signature) = (1, false);
        }
        self
    }
    pub fn save(&self) -> anyhow::Result<()> {
        std::fs::create_dir_all(home())?;
        write_atomic(&file(), &serde_json::to_vec_pretty(self)?)
    }
}

pub type Key = (String, u64);

/// The newest review of everything that has one. Older ones go when a new one is finished.
pub fn reviews() -> BTreeMap<String, Review> {
    all::<Review>("reviews").into_iter().map(|mut r| {
        // Nothing runs by itself after a restart.
        if r.state == State::Running {
            (r.state, r.error) = (State::Stopped, "PullPatrol was closed during this review.".into());
            r.step.clear();
            r.axes.iter_mut().filter(|a| matches!(a.state, State::Running | State::Waiting)).for_each(|a| a.state = State::Stopped);
        }
        (r.id.clone(), r)
    }).collect()
}
pub fn save_review(r: &Review) -> anyhow::Result<()> {
    write("reviews", &r.id, r)
}
pub fn drop_review(id: &str) {
    let _ = std::fs::remove_file(home().join("reviews").join(format!("{id}.json")));
}

pub fn triages() -> BTreeMap<Key, Triage> {
    all::<Triage>("triage").into_iter().map(|mut t| {
        if t.state == State::Running {
            (t.state, t.error) = (State::Stopped, "PullPatrol was closed meanwhile.".into());
            t.step.clear();
        }
        ((t.repo.clone(), t.number), t)
    }).collect()
}
pub fn save_triage(t: &Triage) -> anyhow::Result<()> {
    write("triage", &format!("{}__{}", t.repo.replace('/', "__").to_lowercase(), t.number), t)
}

pub fn works() -> BTreeMap<String, Work> {
    all::<Work>("works").into_iter().map(|mut w| {
        if w.busy() && !(w.stage == Stage::Working && !w.rp_thread.is_empty() && !w.rp_request.is_empty()) {
            (w.stage, w.error) = (Stage::Stopped, "PullPatrol was closed while the agent worked. Its files are still there.".into());
        }
        w.follow_branch();
        (w.id.clone(), w)
    }).collect()
}
pub fn save_work(w: &Work) -> anyhow::Result<()> {
    write("works", &w.id, w)
}
pub fn drop_work(id: &str) {
    let _ = std::fs::remove_file(home().join("works").join(format!("{id}.json")));
}
pub fn has_work(id: &str) -> bool {
    home().join("works").join(format!("{id}.json")).exists()
}
pub fn drop_triage(repo: &str, number: u64) {
    let _ = std::fs::remove_file(home().join("triage").join(format!("{}__{number}.json", repo.replace('/', "__").to_lowercase())));
}

pub fn talks() -> BTreeMap<Key, Talk> {
    all::<Talk>("talks").into_iter().map(|mut t| {
        for q in t.turns.iter_mut().filter(|q| q.state == State::Running) {
            (q.state, q.error) = (State::Stopped, "PullPatrol was closed meanwhile.".into());
        }
        ((t.repo.clone(), t.number), t)
    }).collect()
}
fn talk_name(repo: &str, number: u64) -> String {
    format!("{}__{number}", repo.replace('/', "__").to_lowercase())
}
pub fn save_talk(t: &Talk) -> anyhow::Result<()> {
    write("talks", &talk_name(&t.repo, t.number), t)
}
pub fn drop_talk(repo: &str, number: u64) {
    let _ = std::fs::remove_file(home().join("talks").join(format!("{}.json", talk_name(repo, number))));
}

/// Unsent texts, by what they are for.
pub type Drafts = BTreeMap<String, serde_json::Value>;

pub fn drafts() -> Drafts {
    read(home().join("drafts.json")).unwrap_or_default()
}
pub fn save_drafts(d: &Drafts) -> anyhow::Result<()> {
    std::fs::create_dir_all(home())?;
    write_atomic(&home().join("drafts.json"), &serde_json::to_vec(d)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ai_is_mentioned_only_when_chosen() {
        assert!(!Choices::default().signature && !Choices::default().use_river_pilot);
        let old: Book = serde_json::from_str(r#"{"open":"a/b","choices":{"signature":true}}"#).unwrap();
        let mut b = old.renewed();
        assert!(!b.choices.signature && b.open == "a/b");
        b.choices.signature = true;
        let again: Book = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert!(again.renewed().choices.signature, "a choice made since then stays");
    }
}
