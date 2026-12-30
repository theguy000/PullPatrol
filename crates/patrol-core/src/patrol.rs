//! Everything the interface can ask for, and the jobs that run behind it.

use crate::diff::{self, File};
use crate::gh::{self, Issue, IssuePage, Page, Pull, PullPage, Repo, Slug};
use crate::mirror::{Mirror, Range};
use crate::post::{self, Remark};
use crate::proc::git;
use crate::overlap::{self, Clash};
use crate::queue::{Item, Queue, Wish};
use crate::review::{self, Before, Choice, Finding, House, Material, Review, Sent, Since, State, Weight};
use crate::storage::{self, Use};
use crate::store::{self, Book, Choices, Drafts, Key, Own};
use crate::talk::{self, Talk, Turn};
use crate::team::{self, Busy, Got, Note, Room, Team, Teams};
use crate::triage::{self, Triage};
use crate::tripwire::{self, Wire};
use crate::update::{self, Update};
use crate::watch::{self, Need};
use crate::work::{self, Echo, Stage, Work};
use crate::{media, rules, spend};
use anyhow::{anyhow, bail, ensure, Context};
use ghost_core::config::Mode;
use ghost_core::engine::{Event, Kind};
use ghost_core::util::{home, now_ms};
use ghost_core::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use ghost_core::history::Usage;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;

/// Something changed that the interface shows.
#[derive(Serialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum News {
    Review { review: Box<Review> },
    /// A review that began and isn't needed after all.
    ReviewGone { repo: String, number: u64, id: String },
    /// What waits for a reviewer, in its order.
    Queue { queue: Queue },
    /// What the teams are doing.
    Teams { teams: Vec<Team> },
    /// A teammate has reviewed this version already, so no review was started.
    Reused { repo: String, number: u64, by: String },
    Triage { triage: Box<Triage> },
    Work { work: Box<Work> },
    WorkGone { id: String },
    /// From an agent that works on an issue.
    Agent { event: Box<Event> },
    /// Questions about a pull request.
    Talk { talk: Box<Talk> },
    /// How far the download of a repository is. Empty at its end.
    Fetching { repo: String, how: String },
    /// GitHub was asked what is open. `changed` are the repositories where something is different now.
    Looked { at: i64, trouble: String, changed: Vec<String> },
    /// There is a newer version of the app.
    Update { update: Update },
    /// How much of its installer is here, from 0 to 1.
    UpdatePart { part: f64 },
}

/// A change with the commit it branched off from.
pub struct Change {
    pub base: String,
    pub files: Vec<File>,
}

/// What is new since somebody last looked.
#[derive(Serialize, Clone, Debug)]
pub struct Fresh {
    pub since: Since,
    pub files: Vec<File>,
}

/// How the wish to review something ended.
enum Ended {
    Done(Box<Review>),
    /// This teammate is at it.
    Theirs(String),
    /// A teammate's review is there already.
    There(Box<Review>),
}

type Sink = Arc<dyn Fn(News) + Send + Sync>;

/// What ended, for the job that waits for it.
#[derive(Default)]
struct Ends(Mutex<HashMap<String, mpsc::UnboundedSender<bool>>>);

pub struct Patrol {
    pub engine: Arc<Engine>,
    book: Mutex<Book>,
    reviews: Mutex<BTreeMap<String, Review>>,
    triages: Mutex<BTreeMap<Key, Triage>>,
    works: Arc<Mutex<BTreeMap<String, Work>>>,
    talks: Mutex<BTreeMap<Key, Talk>>,
    drafts: Mutex<Drafts>,
    /// Running jobs by the id of what they work on.
    cancels: Mutex<HashMap<String, CancellationToken>>,
    ends: Arc<Ends>,
    queue: Mutex<Queue>,
    /// The queue as the window knows it.
    queue_told: Mutex<String>,
    /// This is the app, and not the tool for the terminal, so what waits is kept for the next start.
    settled: AtomicBool,
    /// True during app shutdown so active River Pilot waits stay persisted for re-attach on restart.
    closing: AtomicBool,
    agent_seats: Arc<Semaphore>,
    teams: Teams,
    gather: tokio::sync::Notify,
    /// The files that open pull requests change, by repository and number, with the version that was looked at.
    touched: Mutex<HashMap<String, HashMap<u64, (String, Vec<String>)>>>,
    /// Diffs that were looked at, by repository and commits.
    diffs: Mutex<Vec<(String, Arc<Change>)>>,
    /// Open issues as last seen, to find doubles.
    issues: Mutex<HashMap<String, Vec<Issue>>>,
    /// What was open when GitHub was last asked.
    now: Mutex<Vec<gh::Now>>,
    nudge: tokio::sync::Notify,
    /// The same for the look at new versions.
    renew: tokio::sync::Notify,
    looking: tokio::sync::Mutex<()>,
    cleaning: tokio::sync::Mutex<()>,
    update: Mutex<Option<Update>>,
    updating: tokio::sync::Mutex<()>,
    sink: Sink,
}

/// What an agent shall take care of on its open pull request.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct GoOn {
    pub note: String,
    /// Addresses of the comments to answer.
    pub comments: Vec<String>,
    pub checks: bool,
    pub conflicts: bool,
}

/// How issues are claimed.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Claim {
    pub numbers: Vec<u64>,
    /// Assign the issue to the account on GitHub.
    pub assign: bool,
    /// Say in a comment that somebody works on it.
    pub tell: bool,
    pub note: String,
    /// "ask" or "auto"
    pub mode: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Reply {
    pub choice: Choice,
    pub body: String,
    pub remarks: Vec<Remark>,
    /// The commit the user looked at.
    pub head: String,
    /// The branch it goes into.
    pub base: String,
}

const SIGNED: &str = "\n\n<sub>Written with the help of an AI in <a href=\"https://github.com/Gh0st2222/PullPatrol\">PullPatrol</a></sub>";

impl Patrol {
    pub fn new(sink: Sink) -> Arc<Self> {
        let ends: Arc<Ends> = Default::default();
        let (out, over) = (sink.clone(), ends.clone());
        let engine = Engine::new(Arc::new(move |e: Event| {
            if let Kind::Ended { ok } = &e.kind {
                if let Some(tx) = over.0.lock().unwrap().get(&e.session) {
                    let _ = tx.send(*ok);
                }
            }
            // Frames and thoughts come many times a second, and nobody looks at them here.
            if !matches!(e.kind, Kind::Browser { .. } | Kind::ScreenFrame { .. } | Kind::Reasoning { .. } | Kind::Windows { .. } | Kind::Screen { .. } | Kind::Output { .. } | Kind::Writing { .. }) {
                out(News::Agent { event: Box::new(e) });
            }
        }));
        let heard = sink.clone();
        crate::mirror::listen(move |slug, how| heard(News::Fetching { repo: slug.to_string(), how: how.into() }));
        let works = Arc::new(Mutex::new(store::works()));
        // Every agent has a folder of its own, but what is always allowed counts for the repository.
        let (folders, at) = (works.clone(), home().join("work"));
        engine.name_folders(move |p| {
            let id = p.strip_prefix(&at).ok()?.components().next()?.as_os_str().to_string_lossy().into_owned();
            folders.lock().unwrap().get(&id).map(|w: &Work| w.repo.clone())
        });
        let mut book = Book::load();
        if book.device.is_empty() {
            book.device = ghost_core::util::id("pc");
        }
        let a = book.choices.agents.clamp(1, 8);
        Arc::new(Self {
            engine,
            book: Mutex::new(book),
            reviews: Mutex::new(store::reviews()),
            triages: Mutex::new(store::triages()),
            works,
            talks: Mutex::new(store::talks()),
            drafts: Mutex::new(store::drafts()),
            cancels: Default::default(),
            ends,
            queue: Mutex::new(Queue::load()),
            queue_told: Default::default(),
            settled: Default::default(),
            closing: Default::default(),
            agent_seats: Arc::new(Semaphore::new(a)),
            teams: Default::default(),
            gather: Default::default(),
            touched: Default::default(),
            diffs: Default::default(),
            issues: Default::default(),
            now: Default::default(),
            nudge: Default::default(),
            renew: Default::default(),
            looking: Default::default(),
            cleaning: Default::default(),
            update: Default::default(),
            updating: Default::default(),
            sink,
        })
    }

    // ---- what is remembered

    pub fn book(&self) -> Book {
        self.book.lock().unwrap().clone()
    }
    pub fn choices(&self) -> Choices {
        self.book.lock().unwrap().choices.clone()
    }
    /// The Pro plan's limits, when `model` (as chosen, or the one for everything) is this app's Pro service.
    fn pro_limits_for(&self, model: &str) -> Option<ghost_core::pro::ProLimits> {
        let full = self.engine.settings().full(model);
        if full.starts_with(&format!("{}:", ghost_core::services::pro_id())) {
            self.engine.pro_cached().map(|m| m.limits)
        } else {
            None
        }
    }
    /// How many reviews (and agents) may run at once: the chosen number, capped by the Pro plan's limit.
    fn review_limit(&self) -> usize {
        let c = self.choices();
        let max = self.pro_limits_for(&c.review_model).or_else(|| self.pro_limits_for(&c.work_model)).map_or(8, |l| (l.max_parallel as usize).clamp(1, 8));
        c.reviews.clamp(1, 8).min(max)
    }
    /// Applies the Pro plan's parallel limit to the saved choices: a Starter plan runs one review and one agent at once.
    pub fn sync_pro_limits(self: &Arc<Self>) {
        let c = self.choices();
        let max = self.pro_limits_for(&c.review_model).or_else(|| self.pro_limits_for(&c.work_model)).map_or(8, |l| (l.max_parallel as usize).clamp(1, 8));
        if c.reviews > max || c.agents > max {
            if self.keep_choices(c).is_ok() {
                self.pump();
            }
        }
    }
    pub fn set_choices(self: &Arc<Self>, c: Choices) -> anyhow::Result<()> {
        self.keep_choices(c)?;
        self.pump();
        Ok(())
    }
    fn keep_choices(&self, mut c: Choices) -> anyhow::Result<()> {
        (c.reviews, c.agents) = (c.reviews.clamp(1, 8), c.agents.clamp(1, 8));
        // On a Pro plan, one review and one agent at once only on Starter, two on Pro, four on Max, eight on Max X2.
        let max = self.pro_limits_for(&c.review_model).or_else(|| self.pro_limits_for(&c.work_model)).map_or(8, |l| (l.max_parallel as usize).clamp(1, 8));
        c.reviews = c.reviews.min(max);
        c.agents = c.agents.min(max);
        c.update_minutes = c.update_minutes.clamp(1, 1440);
        c.limit = if c.limit.is_finite() { c.limit.clamp(0.0, 100_000.0) } else { 0.0 };
        self.nudge.notify_one();
        let mut b = self.book.lock().unwrap();
        if (c.updates, c.update_minutes) != (b.choices.updates, b.choices.update_minutes) {
            self.renew.notify_one();
        }
        let (old, new) = (b.choices.agents.clamp(1, 8), c.agents);
        if new > old {
            self.agent_seats.add_permits(new - old);
        } else if old > new {
            // Seats in use are taken away when they become free.
            let (s, n) = (self.agent_seats.clone(), (old - new) as u32);
            tokio::spawn(async move { if let Ok(p) = s.acquire_many(n).await { p.forget() } });
        }
        b.choices = c;
        b.save()
    }
    pub fn set_own(&self, repo: &str, mut own: Own) -> anyhow::Result<()> {
        // Repositories that review themselves are limited on a Pro plan: 3 on Starter, 15 on Pro, unlimited above.
        if own.auto {
            let b = self.book.lock().unwrap();
            if let Some(max) = self.pro_limits_for(&b.choices.review_model).and_then(|l| l.max_repos) {
                let others = b.own.iter().filter(|(name, o)| o.auto && !name.eq_ignore_ascii_case(repo)).count();
                if others >= max as usize {
                    anyhow::bail!("Your plan includes auto-review on {max} repositor{}. Upgrade for more.", if max == 1 { "y" } else { "ies" });
                }
            }
        }
        let mut b = self.book.lock().unwrap();
        // Only what comes after the switch is reviewed by itself. Nobody wants to pay for a hundred old ones.
        own.since = match b.own.get(repo) { _ if !own.auto => 0, Some(o) if o.auto => o.since, _ => now_ms() };
        b.own.insert(repo.into(), own);
        b.save()
    }
    fn house(&self, repo: &str) -> House {
        let b = self.book.lock().unwrap();
        House { instructions: b.own.get(repo).map(|o| o.instructions.clone()).unwrap_or_default(), language: b.choices.language.clone() }
    }

    /// Commands agents may run without asking, by repository.
    pub fn allowed(&self) -> BTreeMap<String, Vec<String>> {
        self.engine.settings().allowed_commands
    }
    pub fn forbid(&self, repo: &str, command: &str) -> anyhow::Result<()> {
        self.engine.update_settings(|s| {
            if let Some(l) = s.allowed_commands.get_mut(repo) {
                l.retain(|c| c != command);
            }
            s.allowed_commands.retain(|_, l| !l.is_empty());
        })
    }

    pub fn drafts(&self) -> Drafts {
        self.drafts.lock().unwrap().clone()
    }
    /// Keeps an unsent text, or forgets it.
    pub fn keep_draft(&self, key: &str, value: Value) -> anyhow::Result<()> {
        let mut d = self.drafts.lock().unwrap();
        if value.is_null() {
            d.remove(key);
        } else {
            d.insert(key.into(), value);
        }
        store::save_drafts(&d)
    }
    fn keep_repo(&self, r: Repo) -> anyhow::Result<()> {
        let mut b = self.book.lock().unwrap();
        match b.repos.iter_mut().find(|x| x.name.eq_ignore_ascii_case(&r.name)) {
            Some(x) => *x = r,
            None => b.repos.push(r),
        }
        b.save()
    }
    pub async fn add_repo(&self, name: &str) -> anyhow::Result<Repo> {
        let r = gh::repo(&Slug::parse(name)?).await?;
        self.keep_repo(r.clone())?;
        self.open_repo(&r.name)?;
        // Cloned ahead, so that the first review doesn't have to wait for it.
        let m = Mirror::at(&Slug::parse(&r.name)?);
        tokio::spawn(async move { m.ready().await });
        Ok(r)
    }
    pub async fn refresh_repo(&self, name: &str) -> anyhow::Result<Repo> {
        let r = gh::repo(&Slug::parse(name)?).await?;
        self.keep_repo(r.clone())?;
        Ok(r)
    }
    pub fn open_repo(&self, name: &str) -> anyhow::Result<()> {
        let mut b = self.book.lock().unwrap();
        b.open = name.into();
        b.save()
    }
    /// Takes a repository off the list, with everything that was kept for it here.
    pub async fn remove_repo(&self, name: &str) -> anyhow::Result<()> {
        let mine: Vec<Work> = self.works.lock().unwrap().values().filter(|w| w.repo.eq_ignore_ascii_case(name)).cloned().collect();
        ensure!(!mine.iter().any(Work::busy), "Agents still work on issues of this repository. Stop them first.");
        ensure!(!mine.iter().any(|w| w.stage != Stage::Opened && !w.files.is_empty()), "Agents have finished work for this repository that nobody has sent yet. Open the pull requests or throw the work away first. You find it under Agents.");
        ensure!(!self.reviews.lock().unwrap().values().any(|r| r.repo.eq_ignore_ascii_case(name) && r.state == State::Running), "A review of this repository is still running. Stop it first.");
        for w in &mine {
            self.discard(&w.id).await?;
        }
        Mirror::at(&Slug::parse(name)?).delete().await?;
        let old: Vec<Review> = self.reviews.lock().unwrap().values().filter(|r| r.repo.eq_ignore_ascii_case(name)).cloned().collect();
        old.iter().for_each(|r| self.drop_review(&r.id));
        self.triages.lock().unwrap().retain(|k, _| { let gone = k.0.eq_ignore_ascii_case(name); if gone { store::drop_triage(&k.0, k.1) } !gone });
        self.talks.lock().unwrap().retain(|k, _| { let gone = k.0.eq_ignore_ascii_case(name); if gone { store::drop_talk(&k.0, k.1) } !gone });
        self.engine.update_settings(|s| s.allowed_commands.retain(|k, _| !k.eq_ignore_ascii_case(name)))?;
        self.now.lock().unwrap().retain(|n| !n.name.eq_ignore_ascii_case(name));
        self.queue.lock().unwrap().items.retain(|i| !i.repo.eq_ignore_ascii_case(name));
        self.touched.lock().unwrap().remove(name);
        self.teams.forget(None, name);
        let mut b = self.book.lock().unwrap();
        b.rooms.iter_mut().for_each(|r| r.repos.retain(|x| !x.eq_ignore_ascii_case(name)));
        b.own.retain(|k, _| !k.eq_ignore_ascii_case(name));
        b.aside.retain(|k, _| !k.split('#').next().unwrap_or("").eq_ignore_ascii_case(name));
        b.repos.retain(|r| !r.name.eq_ignore_ascii_case(name));
        if b.open.eq_ignore_ascii_case(name) {
            b.open = b.repos.first().map(|r| r.name.clone()).unwrap_or_default();
        }
        b.save()
    }
    async fn repo(&self, slug: &Slug) -> anyhow::Result<Repo> {
        let name = slug.to_string();
        let known = self.book.lock().unwrap().repos.iter().find(|r| r.name.eq_ignore_ascii_case(&name)).cloned();
        match known {
            Some(r) => Ok(r),
            None => gh::repo(slug).await,
        }
    }

    fn drop_review(&self, id: &str) {
        self.reviews.lock().unwrap().remove(id);
        store::drop_review(id);
    }

    /// The review that counts for a pull request, whoever it comes from.
    pub fn review_of(&self, repo: &str, number: u64) -> Option<Review> {
        let head = self.open_pull_of(repo, number).map(|p| p.head).unwrap_or_default();
        let all = self.reviews_in(repo);
        review::pick(all.iter().filter(|r| r.number == number && r.work.is_empty()), &head).cloned()
    }
    pub fn review(&self, id: &str) -> Option<Review> {
        self.reviews.lock().unwrap().get(id).cloned()
    }
    /// The user's own reviews of a repository, and those of teammates.
    pub fn reviews_in(&self, repo: &str) -> Vec<Review> {
        self.all_reviews().into_iter().filter(|r| r.repo == repo).collect()
    }
    fn all_reviews(&self) -> Vec<Review> {
        let mut all: Vec<Review> = self.reviews.lock().unwrap().values().cloned().collect();
        let me = self.me();
        // What this account has shared itself comes back from the team, on the same computer and on others.
        let known: HashSet<String> = all.iter().filter(|r| r.work.is_empty()).map(|r| if r.by.is_empty() { format!("{me}{}{}", r.number, r.head) } else { r.id.clone() }).collect();
        all.extend(self.teams.reviews().into_iter().filter(|r| !known.contains(&r.id) && !(r.by.eq_ignore_ascii_case(&me) && known.contains(&format!("{me}{}{}", r.number, r.head)))));
        all
    }
    pub fn triages_in(&self, repo: &str) -> Vec<Triage> {
        self.triages.lock().unwrap().values().filter(|t| t.repo == repo).cloned().collect()
    }
    pub fn works(&self) -> Vec<Work> {
        let mut w: Vec<Work> = self.works.lock().unwrap().values().cloned().collect();
        w.sort_by_key(|w| std::cmp::Reverse(w.created));
        w
    }
    pub fn work(&self, id: &str) -> anyhow::Result<Work> {
        self.works.lock().unwrap().get(id).cloned().ok_or_else(|| anyhow!("This work isn't there any more."))
    }
    /// How many jobs run now.
    pub fn running(&self) -> usize {
        self.cancels.lock().unwrap().len()
    }

    fn tell_review(&self, r: &Review) {
        self.reviews.lock().unwrap().insert(r.id.clone(), r.clone());
        (self.sink)(News::Review { review: Box::new(r.clone()) });
    }
    fn tell_triage(&self, t: &Triage) {
        self.triages.lock().unwrap().insert((t.repo.clone(), t.number), t.clone());
        (self.sink)(News::Triage { triage: Box::new(t.clone()) });
    }
    /// Changes the work, saves it and shows it.
    fn change_work(&self, id: &str, f: impl FnOnce(&mut Work)) -> anyhow::Result<Work> {
        self.note_work(id, |w| {
            f(w);
            w.updated = now_ms();
        })
    }
    /// The same for what happens on GitHub. The time of the last change stays, because it tells what came after the agent's own work.
    fn note_work(&self, id: &str, f: impl FnOnce(&mut Work)) -> anyhow::Result<Work> {
        let w = {
            let mut all = self.works.lock().unwrap();
            let w = all.get_mut(id).ok_or_else(|| anyhow!("This work isn't there any more."))?;
            f(w);
            w.clone()
        };
        store::save_work(&w)?;
        (self.sink)(News::Work { work: Box::new(w.clone()) });
        Ok(w)
    }

    // ---- reading GitHub

    pub async fn pulls(&self, slug: &Slug, state: &str, after: Option<&str>) -> anyhow::Result<Page<Pull>> {
        gh::pulls(slug, state, after).await
    }
    pub async fn issues(&self, slug: &Slug, state: &str, after: Option<&str>) -> anyhow::Result<Page<Issue>> {
        let p = gh::issues(slug, state, after).await?;
        if state == "open" {
            let mut all = self.issues.lock().unwrap();
            let known = all.entry(slug.to_string()).or_default();
            if after.is_none() {
                known.clear();
            }
            known.extend(p.items.iter().cloned());
        }
        Ok(p)
    }
    pub async fn pull_page(&self, slug: &Slug, number: u64) -> anyhow::Result<PullPage> {
        gh::pull_page(slug, number).await
    }

    /// The diff of a pull request. The local clone is quickest when it has the commits. Otherwise GitHub is asked, so nobody waits for a clone.
    pub async fn pull_diff(&self, slug: &Slug, number: u64, base: &str, head: &str) -> anyhow::Result<Arc<Change>> {
        let key = format!("{slug}#{number}@{head}");
        if let Some(d) = self.cached(&key) {
            return Ok(d);
        }
        let m = Mirror::at(slug);
        let onto = format!("refs/remotes/origin/{base}");
        let here = |r: Range| async { anyhow::Ok(Change { files: m.diff(&r).await?, base: r.base }) };
        let change = if m.has(head).await && m.commit(&onto).await.is_ok() {
            here(m.of_pull(number, base, head).await?).await?
        } else {
            let (text, from) = (format!("repos/{slug}/pulls/{number}"), gh::fork_point(slug, number, base, head));
            match tokio::join!(gh::raw(&text, "application/vnd.github.diff"), from) {
                // Without the commit it began at, only the old versions of pictures are missing.
                (Ok(b), from) => Change { files: diff::parse(&String::from_utf8_lossy(&b)), base: from.unwrap_or_default() },
                // GitHub gives out no diff above a certain size.
                (Err(_), _) => here(m.pull(number, base).await?).await?,
            }
        };
        Ok(self.remember(key, change))
    }

    /// What is different in a change since it was at another commit.
    async fn compare(m: &Mirror, now: &Range, old: &str, at: i64) -> Since {
        let look = async {
            m.bring(old).await?;
            let then = m.range(&now.onto, old).await?;
            anyhow::Ok(diff::moved(&m.diff(&then).await?, &m.diff(now).await?, &m.names(old, &now.head).await?))
        };
        match look.await {
            Ok((files, gone)) => Since { head: old.into(), at, files, gone, lost: false },
            Err(_) => Since { head: old.into(), at, lost: true, ..Default::default() },
        }
    }
    /// The same for the interface, with the difference between the two versions as a diff.
    pub async fn pull_since(&self, slug: &Slug, number: u64, base: &str, old: &str) -> anyhow::Result<Fresh> {
        let m = Mirror::at(slug);
        let now = m.pull(number, base).await?;
        let since = Self::compare(&m, &now, old, 0).await;
        ensure!(!since.lost, "The version you looked at isn't on GitHub any more, so nobody can say what is new.");
        let files = Self::between(&m, &since, &now.head).await?;
        Ok(Fresh { since, files })
    }
    /// The difference between two versions of a change.
    async fn between(m: &Mirror, since: &Since, head: &str) -> anyhow::Result<Vec<File>> {
        let mut files = m.diff(&Range { onto: since.head.clone(), base: since.head.clone(), head: head.into() }).await?;
        // The branch can also have taken in changes of others meanwhile. Those aren't part of this one.
        files.retain(|f| since.files.contains(&f.path) || since.gone.contains(&f.path));
        Ok(files)
    }

    fn cached(&self, key: &str) -> Option<Arc<Change>> {
        self.diffs.lock().unwrap().iter().find(|(k, _)| k == key).map(|(_, d)| d.clone())
    }
    fn remember(&self, key: String, c: Change) -> Arc<Change> {
        let d = Arc::new(c);
        let mut all = self.diffs.lock().unwrap();
        all.retain(|(k, _)| *k != key);
        all.push((key, d.clone()));
        let n = all.len();
        all.drain(..n.saturating_sub(24));
        d
    }
    pub fn wires(&self, files: &[File], page: &PullPage) -> Vec<Wire> {
        tripwire::look(files, &format!("{}\n{}", page.pull.title, page.text))
    }

    /// A file at a commit, for the viewer.
    pub async fn blob(&self, slug: &Slug, sha: &str, path: &str) -> anyhow::Result<Vec<u8>> {
        let m = Mirror::at(slug);
        if m.has(sha).await {
            return m.file(sha, path).await?.ok_or_else(|| anyhow!("The file isn't in this version."));
        }
        ensure!(sha.len() >= 7 && sha.bytes().all(|b| b.is_ascii_hexdigit()), "This isn't a commit.");
        let path = gh::encode(&crate::mirror::clean(path)?);
        gh::raw(&format!("repos/{slug}/contents/{path}?ref={sha}"), "application/vnd.github.raw").await
    }

    // ---- reviews

    fn model(&self, wanted: &str) -> anyhow::Result<String> {
        let s = self.engine.settings();
        ensure!(s.ready(), "No AI service is connected yet. Open Settings and connect one.");
        let m = s.full(if wanted.is_empty() { &s.model } else { wanted });
        ensure!(m.split_once(':').is_some_and(|(of, _)| s.usable(of)), "The model {m} comes from a service that isn't connected. Choose another one in Settings.");
        Ok(m)
    }

    /// The model for something new, if the month's limit allows it.
    fn start(&self, wanted: &str) -> anyhow::Result<String> {
        spend::check(self.choices().limit)?;
        self.model(wanted)
    }

    fn review_model(&self) -> anyhow::Result<String> {
        if self.choices().use_river_pilot {
            let bin = crate::river::exe();
            ensure!(bin.is_file(), "River Pilot CLI wasn't found at {}. Install River Pilot or set PULLPATROL_RIVER_PILOT.", bin.display());
            return Ok("river-pilot".into());
        }
        self.start(&self.choices().review_model)
    }

    /// The signed-in account.
    fn me(&self) -> String {
        self.book.lock().unwrap().repos.first().map(|r| r.viewer.clone()).unwrap_or_default()
    }
    fn open_pull_of(&self, repo: &str, number: u64) -> Option<Pull> {
        self.now.lock().unwrap().iter().find(|n| n.name.eq_ignore_ascii_case(repo)).and_then(|n| n.pulls.iter().find(|p| p.number == number).cloned())
    }

    fn begin(&self, id: &str) -> CancellationToken {
        let c = CancellationToken::new();
        self.cancels.lock().unwrap().insert(id.into(), c.clone());
        c
    }
    fn end(&self, id: &str) {
        self.cancels.lock().unwrap().remove(id);
    }
    /// Stops a review, a triage or an agent.
    pub fn stop(&self, id: &str) {
        if let Some(c) = self.cancels.lock().unwrap().get(id) {
            c.cancel();
        }
        if let Some(r) = self.review(id).filter(|r| r.state == State::Running && !r.rp_thread.is_empty()) {
            let tid = r.rp_thread;
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    let _ = crate::river::stop_thread(&tid).await;
                });
            }
        }
        if let Ok(w) = self.work(id) {
            if !w.session.is_empty() {
                self.engine.stop(&w.session);
            }
            if (w.busy() || !w.rp_request.is_empty()) && !w.rp_thread.is_empty() {
                let _ = self.change_work(id, |x| {
                    x.rp_request.clear();
                    x.rp_waiting.clear();
                });
                let tid = w.rp_thread;
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(async move {
                        let _ = crate::river::stop_thread(&tid).await;
                    });
                }
            }
        }
    }
    pub fn stop_all(&self) {
        self.closing.store(true, Ordering::Relaxed);
        self.cancels.lock().unwrap().values().for_each(CancellationToken::cancel);
        self.engine.stop_all();
    }

    /// Re-attaches background waits for River Pilot threads that were still running when PullPatrol exited.
    pub fn resume_river_works(self: &Arc<Self>) {
        let pending: Vec<(String, String)> = self
            .works
            .lock()
            .unwrap()
            .values()
            .filter(|w| w.stage == Stage::Working && !w.rp_thread.is_empty() && !w.rp_request.is_empty())
            .map(|w| (w.id.clone(), w.repo.clone()))
            .collect();
        for (id, repo) in pending {
            let Ok(slug) = Slug::parse(&repo) else { continue };
            let cancel = self.begin(&id);
            let me = self.clone();
            tokio::spawn(async move {
                let seat = tokio::select! { s = me.agent_seats.clone().acquire_owned() => s.ok(), _ = cancel.cancelled() => None };
                let done = async {
                    ensure!(seat.is_some(), "Stopped.");
                    me.drive(&slug, &id, String::new(), &cancel).await
                };
                me.close_work(&id, done.await, &cancel);
            });
        }
    }

    // ---- the queue

    pub fn queue(&self) -> Queue {
        self.queue.lock().unwrap().clone()
    }
    /// Wants a pull request to be reviewed. It starts as soon as a reviewer is free and nothing holds it up.
    pub fn want_review(self: &Arc<Self>, slug: &Slug, number: u64, title: &str, mut wish: Wish) -> anyhow::Result<()> {
        self.review_model()?;
        let repo = slug.to_string();
        if self.reviews.lock().unwrap().values().any(|r| r.repo == repo && r.number == number && r.work.is_empty() && r.state == State::Running) {
            return Ok(());
        }
        // The review of somebody else doesn't answer this question.
        wish.own |= !wish.text.trim().is_empty();
        let mut item = Item::new("pull", &repo, number, title, wish);
        item.checks = !item.wish.now && self.choices().wait_checks && self.open_pull_of(&repo, number).is_some_and(|p| p.checks == "run");
        self.line_up(item);
        Ok(())
    }
    /// The same for a look into an issue.
    pub fn want_triage(self: &Arc<Self>, slug: &Slug, number: u64, now: bool) -> anyhow::Result<()> {
        self.start(&self.choices().review_model)?;
        let key = (slug.to_string(), number);
        if self.triages.lock().unwrap().get(&key).is_some_and(|t| t.state == State::Running) {
            return Ok(());
        }
        let title = self.now.lock().unwrap().iter().find(|n| n.name == key.0).and_then(|n| n.issues.iter().find(|i| i.number == number).map(|i| i.title.clone())).unwrap_or_default();
        self.line_up(Item::new("issue", &key.0, number, &title, Wish { now, ..Default::default() }));
        Ok(())
    }
    fn line_up(self: &Arc<Self>, mut item: Item) {
        let limit = self.review_limit();
        {
            let mut q = self.queue.lock().unwrap();
            // A click counts also while the queue stands still, as long as somebody is free.
            item.wish.now |= !q.paused.is_empty() && q.busy < limit && !item.checks;
            q.add(item);
        }
        self.pump();
    }
    pub fn queue_shift(self: &Arc<Self>, id: &str, by: i64) {
        self.queue.lock().unwrap().shift(id, by);
        self.pump();
    }
    pub fn queue_drop(self: &Arc<Self>, id: &str) {
        self.queue.lock().unwrap().remove(id);
        self.pump();
    }
    /// Starts something at once, whatever it was waiting for.
    pub fn queue_now(self: &Arc<Self>, id: &str) {
        if let Some(i) = self.queue.lock().unwrap().items.iter_mut().find(|i| i.id == id) {
            (i.wish.now, i.wish.own) = (true, i.wish.own || i.hold == "team");
        }
        self.pump();
    }
    pub fn queue_pause(self: &Arc<Self>, on: bool) {
        self.queue.lock().unwrap().paused = if on { "user" } else { "" }.into();
        self.pump();
    }

    /// Whether something keeps this one from being reviewed. None if a teammate's review of the same version is there, so that nothing has to be done.
    fn hold(&self, i: &Item) -> Option<(String, String)> {
        let free = (String::new(), String::new());
        if i.wish.now || i.kind != "pull" {
            return Some(free);
        }
        let p = self.open_pull_of(&i.repo, i.number);
        if let Some(room) = self.room_of(&i.repo).filter(|_| !i.wish.own) {
            let head = p.as_ref().map(|p| p.head.clone()).unwrap_or_default();
            if self.theirs(&i.repo, i.number, &head).is_some() {
                return None;
            }
            if let Some(who) = self.teams.reviewer(&room, &self.me(), &self.book().device, &i.repo, i.number, &head) {
                return Some(("team".into(), who));
            }
        }
        Some(match p.filter(|_| i.checks).map(|p| p.checks).as_deref() { Some("run") => ("checks".into(), String::new()), Some("bad") => ("failed".into(), String::new()), _ => free })
    }

    /// Starts what may start, and tells the window how the queue looks then.
    fn pump(self: &Arc<Self>) {
        let c = self.choices();
        let (mut start, mut there) = (vec![], vec![]);
        let q = {
            let mut q = self.queue.lock().unwrap();
            let holds: Vec<_> = q.items.iter().map(|i| self.hold(i)).collect();
            let mut keep = holds.iter();
            q.items.retain(|i| { let stays = keep.next().is_some_and(Option::is_some); if !stays { there.push(i.clone()) } stays });
            for (i, h) in q.items.iter_mut().zip(holds.into_iter().flatten()) {
                (i.hold, i.who) = h;
            }
            if q.items.is_empty() {
                q.paused.clear();
            } else if spend::check(c.limit).is_err() {
                q.paused = "limit".into();
            } else if q.paused == "limit" {
                q.paused.clear();
            }
            let limit = c.reviews.clamp(1, 8).min(self.pro_limits_for(&c.review_model).or_else(|| self.pro_limits_for(&c.work_model)).map_or(8, |l| (l.max_parallel as usize).clamp(1, 8)));
            while let Some(i) = q.next(limit) {
                start.push(i);
            }
            q.clone()
        };
        let text = json!(q).to_string();
        if *self.queue_told.lock().unwrap() != text {
            *self.queue_told.lock().unwrap() = text;
            if self.settled.load(Ordering::Relaxed) {
                q.save();
            }
            (self.sink)(News::Queue { queue: q });
            self.gather.notify_one();
        }
        for i in there {
            if let Some(r) = self.open_pull_of(&i.repo, i.number).and_then(|p| self.theirs(&i.repo, i.number, &p.head)) {
                self.reuse(&r);
            }
        }
        for i in start {
            if i.kind == "issue" { self.launch_triage(i) } else { self.launch_review(i) }
        }
    }
    /// A reviewer is free again.
    fn seat_free(self: &Arc<Self>) {
        {
            let mut q = self.queue.lock().unwrap();
            q.busy = q.busy.saturating_sub(1);
        }
        self.pump();
        self.gather.notify_one();
    }

    fn launch_review(self: &Arc<Self>, item: Item) {
        let model = self.review_model();
        let mut r = Review::new(&item.repo, item.number, &item.title, model.as_deref().unwrap_or(""));
        self.tell_review(&r);
        let cancel = self.begin(&r.id);
        let me = self.clone();
        tokio::spawn(async move {
            let id = r.id.clone();
            let end = match (model, Slug::parse(&item.repo)) {
                (Ok(_), Ok(slug)) => me.review_pull(&slug, r, &item.wish, cancel).await,
                (Err(e), _) | (_, Err(e)) => {
                    (r.state, r.error, r.finished, r.step) = (State::Failed, e.to_string(), now_ms(), String::new());
                    me.tell_review(&r);
                    Ended::Done(Box::new(r))
                }
            };
            match end {
                Ended::Done(done) => {
                    // A review that didn't get anywhere doesn't replace one that did.
                    if done.state == State::Done {
                        let gone: Vec<String> = me.reviews.lock().unwrap().values().filter(|x| x.number == done.number && x.repo == done.repo && x.work.is_empty() && x.id != done.id).map(|x| x.id.clone()).collect();
                        gone.iter().for_each(|g| me.drop_review(g));
                    }
                    spend::add("review", &done.repo, done.usage.cost);
                    let _ = store::save_review(&done);
                }
                Ended::Theirs(who) => {
                    me.forget_review(&item, &id);
                    let mut q = me.queue.lock().unwrap();
                    q.items.insert(0, Item { hold: "team".into(), who, wish: Wish { now: false, ..item.wish }, ..item });
                }
                Ended::There(review) => {
                    me.forget_review(&item, &id);
                    me.reuse(&review);
                }
            }
            me.end(&id);
            me.seat_free();
        });
    }
    /// It had begun, and then a teammate was quicker.
    fn forget_review(&self, i: &Item, id: &str) {
        self.reviews.lock().unwrap().remove(id);
        (self.sink)(News::ReviewGone { repo: i.repo.clone(), number: i.number, id: id.into() });
    }

    // ---- reviews

    /// What a full review costs here, as far as anybody can say: this one, or the average of the user's own.
    fn worth(&self, r: Option<&Review>) -> (u64, f64) {
        let tokens = |u: &Usage| u.input + u.output;
        if let Some(r) = r.filter(|r| !r.again && tokens(&r.usage) > 0) {
            return (tokens(&r.usage), r.usage.cost);
        }
        let all = self.reviews.lock().unwrap();
        let full: Vec<&Review> = all.values().filter(|r| r.by.is_empty() && r.work.is_empty() && !r.again && r.whole() && tokens(&r.usage) > 0).collect();
        let n = full.len().max(1);
        (full.iter().map(|r| tokens(&r.usage)).sum::<u64>() / n as u64, full.iter().map(|r| r.usage.cost).sum::<f64>() / n as f64)
    }
    /// A teammate's review took the place of an own one.
    fn reuse(&self, r: &Review) {
        let (tokens, cost) = self.worth(None);
        spend::save("team", &format!("{}#{}@{}", r.repo, r.number, r.head), tokens, cost);
        (self.sink)(News::Reused { repo: r.repo.clone(), number: r.number, by: r.by.clone() });
    }
    /// A teammate's finished review of exactly this version.
    fn theirs(&self, repo: &str, number: u64, head: &str) -> Option<Review> {
        let me = self.me();
        self.teams.reviews().into_iter().filter(|r| r.number == number && r.head == head && r.repo.eq_ignore_ascii_case(repo) && !r.by.eq_ignore_ascii_case(&me) && r.whole()).max_by_key(|r| r.finished)
    }

    async fn review_pull(self: &Arc<Self>, slug: &Slug, mut r: Review, wish: &Wish, cancel: CancellationToken) -> Ended {
        let (room, me, device) = (self.room_of(&r.repo), self.me(), self.book().device);
        let begin = async {
            let page = gh::pull_page(slug, r.number).await?;
            r.title.clone_from(&page.pull.title);
            let m = Mirror::at(slug);
            let range = tokio::select! { x = m.pull(r.number, &page.pull.base) => x?, _ = cancel.cancelled() => bail!("Stopped.") };
            r.head.clone_from(&range.head);
            if let Some(room) = &room {
                r.step = "Asking the team".into();
                self.tell_review(&r);
                if let Some(t) = self.theirs(&r.repo, r.number, &range.head).filter(|_| !wish.own) {
                    return Ok(Err(Ended::There(Box::new(t))));
                }
                if let Got::Theirs(who) = self.teams.claim(room, &me, &device, &r.repo, r.number, &range.head, wish.own).await {
                    return Ok(Err(Ended::Theirs(who)));
                }
                self.gather.notify_one();
                r.step = "Fetching the change".into();
            }
            let mut material = self.material(slug, page, &r.model, &wish.text).await;
            // What was found last time, if there are other commits now. It can be a teammate's review as well.
            let old = self.all_reviews().into_iter().filter(|x| x.repo == r.repo && x.number == r.number && x.work.is_empty() && x.whole() && x.head != range.head).max_by_key(|x| x.started);
            if let Some(o) = &old {
                if let Some(kept) = self.build_on(&m, &range, &mut r, o, &mut material, wish.whole).await {
                    return Ok(Ok((m, range, material, old, Some(kept))));
                }
            }
            anyhow::Ok(Ok((m, range, material, old, None)))
        };
        let done = match begin.await {
            Ok(Err(other)) => return other,
            Ok(Ok((_, _, _, old, Some(kept)))) => {
                self.tell_review(&kept);
                let (tokens, cost) = self.worth(old.as_ref());
                spend::save("same", &format!("{}#{}@{}", kept.repo, kept.number, kept.head), tokens, cost);
                kept
            }
            Ok(Ok((m, range, material, old, None))) => {
                let job = review::Job { engine: &self.engine, mirror: &m, range, material, cancel, tell: &|r| self.tell_review(r) };
                let done = if r.model == "river-pilot" { review::run_river(job, r).await } else { review::run(job, r).await };
                if done.again && done.whole() {
                    let (tokens, cost) = self.worth(old.as_ref());
                    let (less, cheaper) = (tokens.saturating_sub(done.usage.input + done.usage.output), cost - done.usage.cost);
                    if less > 0 {
                        spend::save("again", &format!("{}#{}@{}", done.repo, done.number, done.head), less, cheaper);
                    }
                }
                done
            }
            Err(e) => {
                (r.state, r.error) = if cancel.is_cancelled() { (State::Stopped, String::new()) } else { (State::Failed, e.to_string()) };
                r.axes.iter_mut().for_each(|a| a.state = State::Stopped);
                (r.finished, r.step) = (now_ms(), String::new());
                self.tell_review(&r);
                r
            }
        };
        if let Some(room) = &room {
            if done.whole() {
                let _ = self.teams.share(room, &me, &done).await;
            }
            self.teams.release(room, &done.repo, done.number, &done.head).await;
        }
        Ended::Done(Box::new(done))
    }

    /// Lets a review go on from an earlier one: only what is new since then is read, with everything that was said then.
    /// Gives back a finished review if the change itself is still the same, because then there is nothing to read.
    async fn build_on(&self, m: &Mirror, range: &Range, r: &mut Review, old: &Review, material: &mut Material, all: bool) -> Option<Review> {
        let since = Self::compare(m, range, &old.head, old.started).await;
        r.follow(old, since.clone());
        if all || since.lost {
            return None;
        }
        let new = Self::between(m, &since, &range.head).await.ok()?;
        if new.is_empty() && material.wish.trim().is_empty() && old.verdict.as_ref().is_some_and(|v| v.held.is_empty()) {
            let mut kept = old.carried(r, since, &range.head, &range.base);
            let v = kept.verdict.clone().unwrap_or_default();
            kept.verdict = Some(review::decide(&kept, v.choice, &v.why, !material.failing.is_empty()));
            return Some(kept);
        }
        let size = |l: &[File]| l.iter().map(|f| f.added as usize + f.removed as usize).sum::<usize>();
        let whole = m.diff(range).await.map(|f| size(&f)).unwrap_or(0);
        // When nearly everything was written anew, the difference to the old version only confuses.
        if size(&new) * 5 < whole * 4 || new.is_empty() {
            material.before = Some(Before { review: old.clone(), new });
        }
        None
    }

    async fn material(&self, slug: &Slug, page: PullPage, model: &str, wish: &str) -> Material {
        let see = model != "river-pilot" && self.choices().pictures && self.engine.model(model).vision;
        let pictures = if see { media::for_model(&page.html, slug).await } else { vec![] };
        let p = page.pull;
        let passed = page.checks.iter().filter(|c| c.state == "ok").map(|c| c.name.clone()).collect();
        Material { passed, title: p.title, description: page.text, author: p.author, newcomer: p.newcomer, said: page.said, closes: page.closes, failing: page.checks.into_iter().filter(|c| c.state == "bad").map(|c| c.name).collect(), pictures, wish: wish.into(), house: self.house(&slug.to_string()), before: None }
    }

    // ---- questions

    pub fn talk_about(&self, repo: &str, number: u64) -> Talk {
        self.talks.lock().unwrap().get(&(repo.to_string(), number)).cloned().unwrap_or_else(|| Talk { repo: repo.into(), number, turns: vec![] })
    }
    fn tell_turn(&self, key: &Key, t: &Turn) {
        let talk = {
            let mut all = self.talks.lock().unwrap();
            let talk = all.entry(key.clone()).or_insert_with(|| Talk { repo: key.0.clone(), number: key.1, turns: vec![] });
            match talk.turns.iter_mut().find(|x| x.id == t.id) {
                Some(x) => *x = t.clone(),
                None => talk.turns.push(t.clone()),
            }
            let n = talk.turns.len();
            talk.turns.drain(..n.saturating_sub(talk::KEEP));
            talk.clone()
        };
        if t.state != State::Running || t.step.is_empty() {
            let _ = store::save_talk(&talk);
        }
        (self.sink)(News::Talk { talk: Box::new(talk) });
    }
    /// Asks something about a pull request. One question at a time, because each one builds on the answers before.
    pub fn ask(self: &Arc<Self>, slug: &Slug, number: u64, text: &str) -> anyhow::Result<()> {
        ensure!(!text.trim().is_empty(), "Write a question first.");
        let model = self.start(&self.choices().review_model)?;
        let key = (slug.to_string(), number);
        let before = self.talk_about(&key.0, number).turns;
        ensure!(!before.iter().any(|t| t.state == State::Running), "The last question is still being answered.");
        let t = Turn { id: ghost_core::util::id("ask"), ask: ghost_core::util::clip(text.trim(), 8_000), state: State::Running, at: now_ms(), ..Default::default() };
        self.tell_turn(&key, &t);
        let cancel = self.begin(&t.id);
        let (me, slug) = (self.clone(), slug.clone());
        tokio::spawn(async move {
            let (id, mut t2) = (t.id.clone(), t.clone());
            let work = async {
                let page = gh::pull_page(&slug, number).await?;
                let m = Mirror::at(&slug);
                let range = m.pull(number, &page.pull.base).await?;
                t2.head.clone_from(&range.head);
                let review = me.review_of(&key.0, number).filter(|r| r.state == State::Done && r.head == range.head);
                let material = me.material(&slug, page, &model, "").await;
                anyhow::Ok(talk::run(talk::Job { engine: &me.engine, mirror: &m, range, material, review, model: &model, cancel: cancel.clone(), tell: &|t| me.tell_turn(&key, t) }, &before, t2).await)
            };
            let done = tokio::select! { d = work => d, _ = cancel.cancelled() => Ok(Turn { state: State::Stopped, ..t.clone() }) };
            let done = done.unwrap_or_else(|e| Turn { state: State::Failed, error: e.to_string(), ..t });
            me.end(&id);
            spend::add("question", &key.0, done.cost);
            me.tell_turn(&key, &done);
        });
        Ok(())
    }
    pub fn forget_talk(&self, repo: &str, number: u64) -> anyhow::Result<()> {
        ensure!(!self.talk_about(repo, number).turns.iter().any(|t| t.state == State::Running), "The last question is still being answered.");
        self.talks.lock().unwrap().remove(&(repo.to_string(), number));
        store::drop_talk(repo, number);
        Ok(())
    }

    // ---- issues

    fn launch_triage(self: &Arc<Self>, item: Item) {
        let model = self.model(&self.choices().review_model);
        let key = (item.repo.clone(), item.number);
        let mut t = Triage::new(&key.0, &Issue { number: item.number, title: item.title, ..Default::default() }, model.as_deref().unwrap_or(""));
        t.step = "Reading the issue".into();
        let cancel = self.begin(&t.id);
        if let Some(b) = self.triages.lock().unwrap().get(&key).filter(|_| t.title.is_empty()) {
            t.title.clone_from(&b.title);
        }
        self.tell_triage(&t);
        let me = self.clone();
        tokio::spawn(async move {
            let id = t.id.clone();
            let done = me.triage(t, model.err(), cancel).await;
            spend::add("issue", &done.repo, done.usage.cost);
            let _ = store::save_triage(&done);
            me.end(&id);
            me.seat_free();
        });
    }

    async fn triage(self: &Arc<Self>, mut t: Triage, trouble: Option<anyhow::Error>, cancel: CancellationToken) -> Triage {
        let begin = async {
            if let Some(e) = trouble {
                return Err(e);
            }
            let slug = Slug::parse(&t.repo)?;
            let page = gh::issue_page(&slug, t.number).await?;
            let see = self.choices().pictures && self.engine.model(&t.model).vision;
            let pictures = if see { media::for_model(&page.html, &slug).await } else { vec![] };
            anyhow::Ok((self.repo(&slug).await?, page, pictures))
        };
        match begin.await {
            Ok((repo, page, pictures)) => {
                let slug = &Slug::parse(&t.repo).expect("it was read before");
                (t.title, t.seen, t.step) = (page.issue.title.clone(), page.issue.updated.clone(), "Reading the issue".into());
                self.tell_triage(&t);
                let others = self.issues.lock().unwrap().get(&slug.to_string()).cloned().unwrap_or_default();
                triage::run(triage::Job { engine: &self.engine, mirror: &Mirror::at(slug), page: &page, labels: &repo.labels, others: &others, branch: &repo.branch, pictures, house: self.house(&slug.to_string()), cancel, tell: &|t| self.tell_triage(t) }, t).await
            }
            Err(e) => {
                (t.state, t.error) = if cancel.is_cancelled() { (State::Stopped, String::new()) } else { (State::Failed, e.to_string()) };
                (t.finished, t.step) = (now_ms(), String::new());
                self.tell_triage(&t);
                t
            }
        }
    }

    // ---- claimed issues

    /// Starts an agent for each issue. Returns what was started.
    pub async fn claim(self: &Arc<Self>, slug: &Slug, c: Claim) -> anyhow::Result<Vec<Work>> {
        ensure!(!c.numbers.is_empty(), "Choose an issue first.");
        ensure!(c.numbers.len() <= 20, "Claim at most 20 issues at once.");
        let use_rp = self.choices().use_river_pilot;
        let model = if use_rp {
            let bin = crate::river::exe();
            ensure!(bin.is_file(), "River Pilot CLI wasn't found at {}. Install River Pilot or set PULLPATROL_RIVER_PILOT.", bin.display());
            "river-pilot".into()
        } else {
            self.start(&self.choices().work_model)?
        };
        let repo = self.repo(slug).await?;
        let mut out = vec![];
        for n in &c.numbers {
            let name = slug.to_string();
            if self.works.lock().unwrap().values().any(|w| w.repo == name && w.issue == *n && !matches!(w.stage, Stage::Opened | Stage::Nothing)) {
                ensure!(c.numbers.len() > 1, "An agent already has this issue. You find it under Agents.");
                continue;
            }
            let page = gh::issue_page(slug, *n).await?;
            let t = self.triages.lock().unwrap().get(&(name.clone(), *n)).cloned();
            let labelled = page.issue.labels.iter().any(|l| ["feature", "enhancement", "request", "idea"].iter().any(|w| l.name.to_lowercase().contains(w)));
            let feature = t.as_ref().filter(|t| t.state == State::Done).map_or(labelled, |t| t.kind == "feature");
            let mut w = Work::new(&name, &page, feature, &model);
            w.base = repo.branch.clone();
            self.works.lock().unwrap().insert(w.id.clone(), w.clone());
            let w = self.change_work(&w.id, |_| {})?;
            let cancel = self.begin(&w.id);
            let (me, slug, c, repo, id) = (self.clone(), slug.clone(), c.clone(), repo.clone(), w.id.clone());
            tokio::spawn(async move {
                let seat = tokio::select! { s = me.agent_seats.clone().acquire_owned() => s.ok(), _ = cancel.cancelled() => None };
                let done = async {
                    ensure!(seat.is_some(), "Stopped.");
                    let first = me.prepare(&slug, &id, &page, t.as_ref(), &c, &repo).await?;
                    me.drive(&slug, &id, first, &cancel).await
                };
                me.close_work(&id, done.await, &cancel);
            });
            out.push(w);
        }
        ensure!(!out.is_empty(), "Agents already have all of these issues. You find them under Agents.");
        Ok(out)
    }

    fn close_work(&self, id: &str, done: anyhow::Result<()>, cancel: &CancellationToken) {
        self.end(id);
        if let Err(e) = done {
            if self.closing.load(Ordering::Relaxed)
                && self.work(id).is_ok_and(|w| w.stage == Stage::Working && !w.rp_thread.is_empty() && !w.rp_request.is_empty())
            {
                return;
            }
            let _ = self.change_work(id, |w| {
                (w.stage, w.error) = if cancel.is_cancelled() { (Stage::Stopped, String::new()) } else { (Stage::Failed, e.to_string()) };
            });
        }
    }

    /// Makes the copy and the session. Returns the first message for the agent.
    async fn prepare(&self, slug: &Slug, id: &str, page: &IssuePage, t: Option<&Triage>, c: &Claim, repo: &Repo) -> anyhow::Result<String> {
        let w = self.change_work(id, |w| w.stage = Stage::Preparing)?;
        let m = Mirror::at(slug);
        let from = m.branch(&w.base).await?;
        let dir = w.folder().join(&slug.name);
        let branch = m.copy(&dir, &w.branch_name(), &from).await?;
        let mut notes = vec![];
        // Only after the copy exists, so nobody is told about work that can't begin.
        if c.assign {
            if let Err(e) = post::assign(slug, w.issue, &repo.viewer).await {
                notes.push(format!("The issue couldn't be assigned to you: {e}"));
            }
        }
        if c.tell {
            if let Err(e) = post::comment(slug, w.issue, "I'm working on this.").await {
                notes.push(format!("The comment couldn't be posted: {e}"));
            }
        }
        let session = if w.model == "river-pilot" {
            String::new()
        } else {
            let live = self.engine.create(&dir, Some(match c.mode.as_str() { "ask" => Mode::Ask, _ => Mode::Auto }))?;
            self.engine.change_meta(&live.id, |x| x.model = w.model.clone())?;
            live.id.clone()
        };
        let w = self.change_work(id, |w| {
            (w.dir, w.branch, w.from, w.session, w.notes) = (dir.to_string_lossy().into(), branch, from.clone(), session, notes);
        })?;
        let rules = rules::read(&m, &from, &[]).await?;
        Ok(work::task(&w, page, t.filter(|t| t.state == State::Done), &rules, &self.house(&w.repo).instructions, &c.note))
    }

    /// Lets the agent work, commits what it did, and has it reviewed. Goes around again when the reviewers confirm a blocker.
    async fn drive(self: &Arc<Self>, slug: &Slug, id: &str, mut message: String, cancel: &CancellationToken) -> anyhow::Result<()> {
        let mut refused = false;
        loop {
            let w = self.change_work(id, |w| {
                w.stage = Stage::Working;
                w.error.clear();
                w.rp_waiting.clear();
            })?;
            let is_rp = w.model == "river-pilot" || !w.rp_thread.is_empty();
            if is_rp {
                if !self.wait_for_river(&w, std::mem::take(&mut message), cancel).await? {
                    return Ok(());
                }
            } else {
                self.wait_for_agent(&w, std::mem::take(&mut message), cancel).await?;
            }
            // Read again: the title comes from the report that was just written.
            if let Err(e) = commit(&self.work(id)?).await {
                // Usually a hook of the project that found something. The agent can repair that, once.
                ensure!(!refused, "The changes couldn't be committed. {e}");
                refused = true;
                message = format!("Your changes couldn't be committed. This is what Git said:\n\n{e}\n\nFix what it complains about, then write your report again.");
                continue;
            }
            let m = Mirror { slug: slug.clone(), dir: PathBuf::from(&w.dir) };
            let range = work_range(&w, &m).await?;
            let files = m.diff(&range).await?;
            let w = self.change_work(id, |w| {
                (w.files, w.added, w.removed) = (files.iter().map(|f| f.path.clone()).collect(), files.iter().map(|f| f.added).sum(), files.iter().map(|f| f.removed).sum());
                w.head.clone_from(&range.head);
                w.follow_branch();
                if !w.review.is_empty() {
                    w.review_before = std::mem::take(&mut w.review);
                }
                // On an open pull request, an answer without a new commit is a result too.
                w.stage = if w.pr_number > 0 && w.pushed == w.head { Stage::Ready } else if files.is_empty() { Stage::Nothing } else if self.choices().self_review { Stage::Checking } else { Stage::Ready };
            })?;
            if w.stage != Stage::Checking {
                return Ok(());
            }
            if (w.model == "river-pilot" || !w.rp_thread.is_empty()) && !self.choices().use_river_pilot && !self.engine.settings().ready() {
                self.change_work(id, |w| {
                    w.stage = Stage::Ready;
                    w.notes.push("Self-review was skipped because no AI service is connected in PullPatrol.".into());
                })?;
                return Ok(());
            }
            let r = self.review_work(&w, &m, range, cancel).await?;
            ensure!(!cancel.is_cancelled(), "Stopped.");
            let blocked = r.findings.iter().any(|f| f.status == "confirmed" && f.weight == Weight::Blocker);
            match review::to_fix(&r).filter(|_| blocked && w.rounds == 0 && self.choices().send_back) {
                Some(list) => {
                    self.change_work(id, |w| w.rounds += 1)?;
                    message = format!("Three reviewers have looked at your change, and a fourth has checked what they found. This is what is left:\n\n{list}\n\nLook at each point in the code. Fix what is right, with a test where that makes sense. If a point is wrong, leave the code and say why. Then run the checks again and write your whole report again, for the change as it is now.");
                }
                None => {
                    self.change_work(id, |w| w.stage = Stage::Ready)?;
                    return Ok(());
                }
            }
        }
    }

    async fn wait_for_river(self: &Arc<Self>, w: &Work, message: String, cancel: &CancellationToken) -> anyhow::Result<bool> {
        let (thread_id, request_id) = if w.rp_thread.is_empty() {
            let title = format!("{}#{} {}", w.repo, w.issue, ghost_core::util::clip(&w.title, 80));
            let key = format!("{}-start", w.id);
            let started = crate::river::start_thread(Path::new(&w.dir), &title, &key, &message).await?;
            self.change_work(&w.id, |x| {
                x.rp_thread.clone_from(&started.thread_id);
                x.rp_request.clone_from(&started.request_id);
                x.rp_waiting.clear();
            })?;
            (started.thread_id, started.request_id)
        } else if !message.is_empty() {
            let key = format!("{}-{}", w.id, ghost_core::util::id("rp"));
            let req_id = crate::river::send_message(&w.rp_thread, &key, &message, false).await?;
            self.change_work(&w.id, |x| {
                x.rp_request.clone_from(&req_id);
                x.rp_waiting.clear();
            })?;
            (w.rp_thread.clone(), req_id)
        } else {
            ensure!(!w.rp_request.is_empty(), "No active River Pilot request to wait on.");
            (w.rp_thread.clone(), w.rp_request.clone())
        };
        if cancel.is_cancelled() {
            if !self.closing.load(Ordering::Relaxed) {
                let _ = self.change_work(&w.id, |x| x.rp_request.clear());
                let _ = crate::river::stop_thread(&thread_id).await;
            }
            bail!("Stopped.");
        }
        let outcome = match crate::river::wait_request(&thread_id, &request_id, 3600, cancel).await {
            Ok(Some(o)) => o,
            Ok(None) => bail!("Stopped."),
            Err(e) => {
                if !self.closing.load(Ordering::Relaxed) {
                    let _ = self.change_work(&w.id, |x| {
                        x.rp_request.clear();
                        x.rp_waiting.clear();
                    });
                }
                return Err(e);
            }
        };
        match outcome {
            crate::river::Outcome::Done { thread_id, reply } => {
                self.change_work(&w.id, |x| {
                    x.rp_thread = thread_id;
                    x.rp_request.clear();
                    x.rp_waiting.clear();
                    if !reply.trim().is_empty() {
                        x.set_report(&reply);
                    }
                })?;
                Ok(true)
            }
            crate::river::Outcome::NeedsYou { thread_id, request_id, message } => {
                self.change_work(&w.id, |x| {
                    x.rp_thread = thread_id;
                    x.rp_request = request_id;
                    x.rp_waiting.clone_from(&message);
                    x.stage = Stage::Stopped;
                    x.error = message;
                })?;
                Ok(false)
            }
            crate::river::Outcome::Timeout { thread_id, request_id } => {
                self.change_work(&w.id, |x| {
                    x.rp_thread = thread_id;
                    x.rp_request = request_id;
                    x.rp_waiting.clear();
                    x.stage = Stage::Stopped;
                    x.error = "Still running in River Pilot after 60 minutes. Click Go on to keep waiting.".into();
                })?;
                Ok(false)
            }
            crate::river::Outcome::Unreachable { thread_id, request_id, error } => {
                self.change_work(&w.id, |x| {
                    x.rp_thread = thread_id;
                    x.rp_request = request_id;
                    x.rp_waiting.clear();
                    x.stage = Stage::Stopped;
                    x.error = format!("{error} Click Go on to re-attach once River Pilot is back.");
                })?;
                Ok(false)
            }
        }
    }

    async fn wait_for_agent(self: &Arc<Self>, w: &Work, message: String, cancel: &CancellationToken) -> anyhow::Result<()> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        self.ends.0.lock().unwrap().insert(w.session.clone(), tx);
        let live = self.engine.open(&w.session)?;
        let work = async {
            self.engine.send(&w.session, message, vec![])?;
            let mut ok = rx.recv().await.unwrap_or(false);
            // The agent can stop talking while a long test run goes on, and is woken when that ends.
            let since = Instant::now();
            while ok && !cancel.is_cancelled() && live.processes().iter().any(|p| p["running"] == true) && since.elapsed() < Duration::from_secs(1800) {
                match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                    Ok(Some(o)) => ok = o,
                    Ok(None) => break,
                    Err(_) => {}
                }
            }
            anyhow::Ok(ok)
        };
        let done = tokio::select! {
            r = work => r,
            _ = cancel.cancelled() => Err(anyhow!("Stopped.")),
        };
        self.ends.0.lock().unwrap().remove(&w.session);
        if cancel.is_cancelled() {
            self.engine.stop(&w.session);
        }
        let _ = self.engine.clear_jobs(&w.session);
        let (entries, cost) = live.peek(|s| (s.entries.clone(), s.meta.total.cost));
        spend::add("agent", &w.repo, cost - w.cost);
        self.change_work(&w.id, |w| {
            w.read_log(&entries);
            w.cost = cost;
        })?;
        ensure!(!cancel.is_cancelled(), "Stopped.");
        if !done? {
            let why = entries.iter().rev().find_map(|e| if let ghost_core::Entry::Error { text, .. } = e { Some(text.clone()) } else { None });
            bail!("{}", why.unwrap_or_else(|| "The agent stopped before it was done.".into()));
        }
        Ok(())
    }

    async fn review_work(self: &Arc<Self>, w: &Work, m: &Mirror, range: Range, cancel: &CancellationToken) -> anyhow::Result<Review> {
        let model = self.review_model()?;
        let mut r = Review::new(&w.repo, 0, &w.title, &model);
        r.work.clone_from(&w.id);
        self.tell_review(&r);
        self.change_work(&w.id, |x| x.review.clone_from(&r.id))?;
        let page = gh::issue_page(&Slug::parse(&w.repo)?, w.issue).await?;
        let mut material = Material {
            title: w.pr_title.clone(),
            description: w.pr_body.clone(),
            author: "an AI agent".into(),
            newcomer: false,
            said: vec![],
            closes: vec![gh::Linked { number: w.issue, title: page.issue.title, text: page.text }],
            failing: vec![],
            passed: vec![],
            pictures: vec![],
            house: self.house(&w.repo),
            wish: format!("An AI agent wrote this. Its report may claim more than is true. These commands really ran:\n{}", w.ran.iter().rev().take(25).rev().map(|r| format!("- {} ({})", ghost_core::util::clip(r.command.lines().next().unwrap_or(""), 160), if r.ok { "worked" } else { "failed" })).collect::<Vec<_>>().join("\n")),
            before: None,
        };
        // Round after round, only what the agent has changed since then is read.
        if let Some(o) = self.review(&w.review_before).filter(|o| o.whole() && o.head != range.head) {
            let _ = self.build_on(m, &range, &mut r, &o, &mut material, false).await;
        }
        let job = review::Job { engine: &self.engine, mirror: m, range, material, cancel: cancel.clone(), tell: &|r| self.tell_review(r) };
        let done = if model == "river-pilot" { review::run_river(job, r).await } else { review::run(job, r).await };
        let old: Vec<String> = self.reviews.lock().unwrap().values().filter(|x| x.work == w.id && x.id != done.id).map(|x| x.id.clone()).collect();
        old.iter().for_each(|g| self.drop_review(g));
        spend::add("review", &done.repo, done.usage.cost);
        store::save_review(&done)?;
        Ok(done)
    }

    /// Sends the agent back to work with a note, or lets it go on after it was stopped.
    pub fn send_back(self: &Arc<Self>, id: &str, note: &str) -> anyhow::Result<()> {
        let w = self.work(id)?;
        if w.pr_number > 0 && w.stage != Stage::Working {
            return self.go_on(id, GoOn { note: note.into(), ..Default::default() });
        }
        let is_rp = w.model == "river-pilot" || !w.rp_thread.is_empty();
        if w.stage == Stage::Working {
            if is_rp {
                ensure!(!w.rp_thread.is_empty(), "River Pilot thread hasn't started yet.");
                let (me, id, tid, text) = (self.clone(), id.to_string(), w.rp_thread.clone(), note.to_string());
                let key = format!("{id}-{}", ghost_core::util::id("steer"));
                tokio::spawn(async move {
                    if let Err(e) = crate::river::send_message(&tid, &key, &text, true).await {
                        let _ = me.change_work(&id, |x| x.notes.push(format!("Couldn't send note to River Pilot: {e}")));
                    }
                });
                return Ok(());
            }
            // It reads the note before its next step.
            return self.engine.send(&w.session, note.into(), vec![]);
        }
        ensure!(!w.busy(), "This work is still being checked. Wait until that is done.");
        ensure!((!w.session.is_empty() || !w.rp_thread.is_empty()) && PathBuf::from(&w.dir).is_dir(), "This work never got its copy of the repository or River Pilot thread. Throw it away and claim the issue again.");
        if !is_rp {
            self.start(&w.model)?;
        }
        let cancel = self.begin(id);
        let resume_rp = is_rp && note.trim().is_empty() && !w.rp_thread.is_empty() && !w.rp_request.is_empty();
        let message = if resume_rp {
            String::new()
        } else if note.trim().is_empty() {
            "Go on where you stopped. Look at the state of the files first. At the end, write your whole report again.".into()
        } else {
            format!("The maintainer looked at your work and says:\n\n{}\n\nChange what is needed, run the checks again, and write your whole report again for the change as it is then.", note.trim())
        };
        let (me, id, slug) = (self.clone(), id.to_string(), Slug::parse(&w.repo)?);
        self.change_work(&id, |w| { (w.stage, w.error) = (Stage::Queued, String::new()); w.rp_waiting.clear(); })?;
        tokio::spawn(async move {
            let seat = tokio::select! { s = me.agent_seats.clone().acquire_owned() => s.ok(), _ = cancel.cancelled() => None };
            let done = async {
                ensure!(seat.is_some(), "Stopped.");
                me.drive(&slug, &id, message, &cancel).await
            };
            me.close_work(&id, done.await, &cancel);
        });
        Ok(())
    }

    /// Lets the agent of an open pull request take care of what was said there, of failed checks and of conflicts.
    pub fn go_on(self: &Arc<Self>, id: &str, g: GoOn) -> anyhow::Result<()> {
        let w = self.work(id)?;
        ensure!(w.pr_number > 0, "There is no pull request yet.");
        ensure!(!w.is_over(), "The pull request is {} already.", w.over);
        ensure!(!w.busy(), "The agent is still at work.");
        ensure!(!g.note.trim().is_empty() || !g.comments.is_empty() || g.checks || g.conflicts || w.stage != Stage::Opened, "Choose what the agent should do.");
        if w.model != "river-pilot" && w.rp_thread.is_empty() {
            self.start(&w.model)?;
        }
        let cancel = self.begin(id);
        let (me, id, slug) = (self.clone(), id.to_string(), Slug::parse(&w.repo)?);
        self.change_work(&id, |w| { (w.stage, w.rounds, w.error) = (Stage::Queued, 0, String::new()); w.rp_request.clear(); w.rp_waiting.clear(); })?;
        tokio::spawn(async move {
            let seat = tokio::select! { s = me.agent_seats.clone().acquire_owned() => s.ok(), _ = cancel.cancelled() => None };
            let done = async {
                ensure!(seat.is_some(), "Stopped.");
                let first = me.catch_up(&slug, &id, g).await?;
                me.drive(&slug, &id, first, &cancel).await
            };
            me.close_work(&id, done.await, &cancel);
        });
        Ok(())
    }

    /// Brings the copy to where the pull request is on GitHub, and writes down what there is to do.
    async fn catch_up(&self, slug: &Slug, id: &str, g: GoOn) -> anyhow::Result<String> {
        let w = self.change_work(id, |w| w.stage = Stage::Preparing)?;
        let page = gh::pull_page(slug, w.pr_number).await?;
        ensure!(page.pull.state == "open", "The pull request is {} already.", page.pull.state);
        let (m, dir) = (Mirror::at(slug), PathBuf::from(&w.dir));
        let there = m.pull(w.pr_number, &w.base).await?.head;
        if !dir.is_dir() {
            m.copy_again(&dir, &w.branch, &there).await?;
        } else {
            if commit(&w).await.is_err() {
                // A merge that was never finished begins again below.
                git(&dir, &["merge", "--abort"]).await?;
            }
            let copy = Mirror { slug: slug.clone(), dir: dir.clone() };
            let here = copy.commit("HEAD").await?;
            if here != there && !copy.is_before(&there, &here).await {
                // Somebody else has pushed to the branch.
                if let Err(e) = git(&dir, &["merge", "--no-edit", "-q", &there]).await {
                    let _ = git(&dir, &["merge", "--abort"]).await;
                    bail!("Somebody else has changed the same places on this branch, and the agent's own commits don't fit any more. {e}");
                }
            }
        }
        let conflicts = if g.conflicts { Some(begin_merge(&m, &dir, &w.base).await?) } else { None };
        let mut e = Echo { note: g.note, conflicts, said: page.said.into_iter().filter(|s| g.comments.contains(&s.url)).collect(), failed: vec![] };
        if g.checks {
            for c in page.checks.iter().filter(|c| c.state == "bad").take(4) {
                e.failed.push((c.name.clone(), gh::failure(slug, c).await));
            }
        }
        let w = self.change_work(id, |w| w.pushed = there)?;
        Ok(work::again(&w, &e))
    }

    /// Pushes the agent's new commits to its pull request, and posts its answer if there is one.
    pub async fn push_more(&self, id: &str, answer: &str) -> anyhow::Result<Work> {
        let w = self.work(id)?;
        ensure!(w.pr_number > 0 && !w.busy(), "There is nothing to push now.");
        let (slug, m) = (Slug::parse(&w.repo)?, Mirror { slug: Slug::parse(&w.repo)?, dir: PathBuf::from(&w.dir) });
        let head = m.commit("HEAD").await?;
        if head != w.pushed {
            let to = if w.head_repo.is_empty() { &w.repo } else { &w.head_repo };
            post::push(&m.dir, to, &w.branch).await?;
        }
        let w = self.change_work(id, |w| {
            (w.pushed, w.stage) = (head.clone(), Stage::Opened);
            (w.pr_news, w.pr_checks) = Default::default();
            w.error.clear();
        })?;
        if !answer.trim().is_empty() {
            post::comment(&slug, w.pr_number, &self.signed(answer)).await.map_err(|e| anyhow!("The commits are on GitHub, but the answer couldn't be posted. {e}"))?;
        }
        self.nudge.notify_one();
        Ok(w)
    }

    /// The change an agent has made. `new` leaves out what is on GitHub already.
    pub async fn work_diff(&self, id: &str, new: bool) -> anyhow::Result<Vec<File>> {
        let w = self.work(id)?;
        ensure!(!w.dir.is_empty(), "There is nothing to see yet.");
        let slug = Slug::parse(&w.repo)?;
        if !PathBuf::from(&w.dir).is_dir() {
            // The copy was cleaned up, and the pull request has the same commits.
            ensure!(w.pr_number > 0, "The agent's copy isn't there any more.");
            let m = Mirror::at(&slug);
            return m.diff(&m.pull(w.pr_number, &w.base).await?).await;
        }
        let m = Mirror { slug, dir: PathBuf::from(&w.dir) };
        if new && !w.pushed.is_empty() {
            return m.diff(&Range { onto: w.pushed.clone(), base: w.pushed.clone(), head: m.commit("HEAD").await? }).await;
        }
        m.diff(&work_range(&w, &m).await?).await
    }

    pub async fn open_pull(&self, id: &str, title: &str, body: &str, draft: bool) -> anyhow::Result<Work> {
        ensure!(!self.work(id)?.busy(), "The agent is still at work.");
        let w = self.note_work(id, Work::follow_branch)?;
        ensure!(w.pr_number == 0, "The pull request is open already.");
        ensure!(!w.files.is_empty(), "There is no change to send.");
        let slug = Slug::parse(&w.repo)?;
        let repo = self.repo(&slug).await?;
        let body = self.signed(body);
        let offer = post::Offer { dir: &PathBuf::from(&w.dir), branch: &w.branch, base: &w.base, title, body: &body, draft, me: &repo.viewer, can_push: repo.can_push() };
        let head = Mirror { slug: slug.clone(), dir: PathBuf::from(&w.dir) }.commit("HEAD").await?;
        let (number, url, to) = post::offer(&slug, offer).await?;
        self.nudge.notify_one();
        self.change_work(id, |w| {
            (w.head_repo, w.pushed) = (to, head);
            (w.pr_title, w.pr_number, w.pr_url, w.stage) = (title.trim().into(), number, url, Stage::Opened);
            w.error.clear();
        })
    }

    /// Takes the work and its copy away. A branch that was pushed stays on GitHub.
    pub async fn discard(&self, id: &str) -> anyhow::Result<()> {
        let w = self.work(id)?;
        self.stop(id);
        for _ in 0..100 {
            if !self.cancels.lock().unwrap().contains_key(id) && (w.session.is_empty() || !self.engine.open(&w.session).is_ok_and(|l| l.is_running())) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if !w.session.is_empty() {
            let _ = self.engine.clear_jobs(&w.session);
        }
        self.drop_copy(&w).await?;
        if !w.session.is_empty() {
            let _ = self.engine.delete(&w.session, false).await;
        }
        let _ = std::fs::remove_dir_all(w.folder());
        let gone: Vec<String> = self.reviews.lock().unwrap().values().filter(|r| r.work == id).map(|r| r.id.clone()).collect();
        gone.iter().for_each(|g| self.drop_review(g));
        self.works.lock().unwrap().remove(id);
        store::drop_work(id);
        (self.sink)(News::WorkGone { id: id.into() });
        Ok(())
    }

    /// Deletes the working copy, and the snapshots that were made of it.
    async fn drop_copy(&self, w: &Work) -> anyhow::Result<()> {
        if w.dir.is_empty() {
            return Ok(());
        }
        let dir = PathBuf::from(&w.dir);
        Mirror::at(&Slug::parse(&w.repo)?).drop_copy(&dir, &w.branch).await?;
        let _ = std::fs::remove_dir_all(w.folder());
        let _ = std::fs::remove_dir_all(ghost_core::checkpoint::folder(&dir));
        Ok(())
    }

    // ---- keeping up

    /// Looks at GitHub every few minutes, and cleans up twice a day. Runs as long as the app does.
    pub async fn keep_watch(self: Arc<Self>) {
        self.settled.store(true, Ordering::Relaxed);
        self.pump();
        self.resume_river_works();
        let (mut cleaned, mut quick) = (None::<Instant>, 0);
        loop {
            let news = self.look().await;
            if cleaned.is_none_or(|t| t.elapsed() > Duration::from_secs(12 * 3600)) {
                cleaned = Some(Instant::now());
                self.tidy(false).await;
            }
            let c = self.choices();
            // Checks of a build server are done after a few minutes, so while some run it looks every minute. Not for ever: some never end.
            let checking = self.now.lock().unwrap().iter().any(|n| n.pulls.iter().any(|p| p.checks == "run"));
            quick = if !checking || news { 0 } else { quick + 1 };
            // A review that waits for checks has to hear of their end, also when nobody wanted regular looks.
            let waits = self.queue.lock().unwrap().items.iter().any(|i| i.hold == "checks");
            let usual = if waits && quick < 90 { 60 } else if c.watch == 0 { 12 * 3600 } else if checking && quick < 30 { 60 } else { c.watch as u64 * 60 };
            let pause = std::env::var("PULLPATROL_WATCH").ok().and_then(|s| s.parse().ok()).unwrap_or(usual);
            tokio::select! { _ = tokio::time::sleep(Duration::from_secs(pause)) => {}, _ = self.nudge.notified() => {} }
        }
    }
    /// Asks every few minutes whether there is a newer version, on its own clock: how often GitHub is looked at doesn't matter here.
    pub async fn keep_fresh(self: Arc<Self>) {
        // The installer of the last update has done its work.
        update::clean();
        let mut asked = None::<Instant>;
        loop {
            let c = self.choices();
            let every = Duration::from_secs(std::env::var("PULLPATROL_FRESH").ok().and_then(|s| s.parse().ok()).unwrap_or(c.update_minutes.max(1) as u64 * 60));
            if c.updates && asked.is_none_or(|t| t.elapsed() >= every) {
                asked = Some(Instant::now());
                let _ = self.check_update().await;
            }
            let pause = if c.updates { every.saturating_sub(asked.map(|t| t.elapsed()).unwrap_or_default()).max(Duration::from_millis(200)) } else { Duration::from_secs(12 * 3600) };
            tokio::select! { _ = tokio::time::sleep(pause) => {}, _ = self.renew.notified() => {} }
        }
    }
    /// Looks at once instead of at the next turn.
    pub fn look_soon(&self) {
        self.nudge.notify_one();
    }

    /// Says whether something has changed.
    async fn look(self: &Arc<Self>) -> bool {
        let _hold = self.looking.lock().await;
        let slugs: Vec<Slug> = self.book().repos.iter().filter_map(|r| Slug::parse(&r.name).ok()).collect();
        if slugs.is_empty() {
            return false;
        }
        let (mut all, mut trouble) = (vec![], String::new());
        for some in slugs.chunks(4) {
            match gh::overview(some).await {
                Ok(n) => all.extend(n),
                Err(e) => trouble = e.to_string(),
            }
        }
        let changed = {
            let mut now = self.now.lock().unwrap();
            let mut changed = vec![];
            for n in all {
                let same = |o: &gh::Now| json!(o) == json!(n);
                match now.iter_mut().find(|o| o.name == n.name) {
                    Some(o) if same(o) => {}
                    Some(o) => { changed.push(n.name.clone()); *o = n }
                    None => { changed.push(n.name.clone()); now.push(n) }
                }
            }
            changed
        };
        self.follow_works().await;
        self.look_at_files().await;
        {
            // Nobody has to review what is merged or closed.
            let now = self.now.lock().unwrap().clone();
            self.queue.lock().unwrap().items.retain(|i| i.kind != "pull" || !now.iter().any(|n| n.whole && n.name == i.repo && !n.pulls.iter().any(|p| p.number == i.number)));
        }
        let news = !changed.is_empty();
        (self.sink)(News::Looked { at: now_ms(), trouble, changed });
        self.review_new();
        self.pump();
        self.gather.notify_one();
        news
    }

    /// Which files the open pull requests change. Asked for once for every version, and only used to warn, so nothing is said when it fails.
    async fn look_at_files(&self) {
        let now = self.now.lock().unwrap().clone();
        for n in &now {
            let Ok(slug) = Slug::parse(&n.name) else { continue };
            let todo: Vec<&Pull> = {
                let mut all = self.touched.lock().unwrap();
                let known = all.entry(n.name.clone()).or_default();
                known.retain(|k, _| n.pulls.iter().any(|p| p.number == *k));
                n.pulls.iter().filter(|p| known.get(&p.number).is_none_or(|(head, _)| *head != p.head)).collect()
            };
            for some in todo.chunks(40) {
                let Ok(got) = gh::touched(&slug, &some.iter().map(|p| p.number).collect::<Vec<_>>()).await else { break };
                let mut all = self.touched.lock().unwrap();
                let known = all.entry(n.name.clone()).or_default();
                for (p, (number, files)) in some.iter().zip(got) {
                    known.insert(number, (p.head.clone(), files));
                }
            }
        }
    }
    /// Pull requests of a repository that solve the same issue or change the same files as another one.
    pub fn overlaps(&self, repo: &str) -> BTreeMap<u64, Vec<Clash>> {
        let Some(pulls) = self.now.lock().unwrap().iter().find(|n| n.name == repo).map(|n| n.pulls.clone()) else { return Default::default() };
        let files = self.touched.lock().unwrap().get(repo).map(|m| m.iter().map(|(k, (_, f))| (*k, f.clone())).collect()).unwrap_or_default();
        overlap::find(&pulls, &files)
    }

    // ---- the team

    /// The team this repository is shared with.
    fn room_of(&self, repo: &str) -> Option<Room> {
        self.book.lock().unwrap().rooms.iter().find(|r| r.has(repo)).cloned()
    }
    fn a_room(&self, name: &str) -> anyhow::Result<Room> {
        self.book.lock().unwrap().rooms.iter().find(|r| r.name.eq_ignore_ascii_case(name)).cloned().ok_or_else(|| anyhow!("You aren't in this team."))
    }
    pub fn teams(&self) -> Vec<Team> {
        let (b, me) = (self.book(), self.me());
        b.rooms.iter().map(|r| self.teams.view(r, &me, &b.device)).collect()
    }
    /// Reads what the teams are doing and tells them what happens here. Runs as long as the app does.
    pub async fn keep_team(self: Arc<Self>) {
        let _ = self.book.lock().unwrap().save();
        let mut tidied = None::<Instant>;
        loop {
            let rooms = self.book().rooms;
            for r in &rooms {
                self.meet(r).await;
            }
            if !rooms.is_empty() {
                (self.sink)(News::Teams { teams: self.teams() });
                self.pump();
                // Only once it is known what is open.
                if tidied.is_none_or(|t| t.elapsed() > Duration::from_secs(6 * 3600)) && !self.now.lock().unwrap().is_empty() {
                    tidied = Some(Instant::now());
                    for r in &rooms {
                        self.tidy_room(r).await;
                    }
                }
            }
            let active = self.teams().iter().any(|t| t.people.iter().any(|p| !p.busy.is_empty())) || self.running() > 0;
            let usual = if rooms.is_empty() { 3600 } else if active { 20 } else { 45 };
            let pause = std::env::var("PULLPATROL_TEAM").ok().and_then(|s| s.parse().ok()).unwrap_or(usual);
            tokio::select! { _ = tokio::time::sleep(Duration::from_secs(pause)) => {}, _ = self.gather.notified() => tokio::time::sleep(Duration::from_millis(300)).await }
        }
    }
    async fn meet(&self, room: &Room) {
        let (me, device) = (self.me(), self.book().device);
        if me.is_empty() {
            return;
        }
        let open: HashSet<(String, u64)> = self.now.lock().unwrap().iter().flat_map(|n| n.pulls.iter().map(|p| (n.name.to_lowercase(), p.number))).collect();
        if let Ok(new) = self.teams.read(room, &me, &|repo, n| open.contains(&(repo.to_lowercase(), n))).await {
            for r in new {
                (self.sink)(News::Review { review: Box::new(r) });
            }
            let _ = self.teams.say(room, &me, &device, self.busy(room, false)).await;
        }
    }
    async fn tidy_room(&self, room: &Room) {
        // Only where all open ones are known, or something that is still open would be taken away.
        let now = self.now.lock().unwrap().clone();
        if room.repos.iter().all(|r| now.iter().any(|n| n.whole && n.name.eq_ignore_ascii_case(r))) {
            self.teams.tidy(room, &self.me(), &now.iter().flat_map(|n| n.pulls.iter().map(|p| (n.name.to_lowercase(), p.number))).collect()).await;
        }
    }
    /// What this computer is doing in the repositories of a room. `last` is what stays when the program is closed.
    fn busy(&self, room: &Room, last: bool) -> Vec<Busy> {
        let mut out = vec![];
        if !last {
            out.extend(self.reviews.lock().unwrap().values().filter(|r| r.state == State::Running && r.work.is_empty()).map(|r| Busy { id: r.id.clone(), kind: "review".into(), repo: r.repo.clone(), number: r.number, title: r.title.clone(), head: r.head.clone(), stage: "run".into(), since: r.started, ..Default::default() }));
            out.extend(self.triages.lock().unwrap().values().filter(|t| t.state == State::Running).map(|t| Busy { id: t.id.clone(), kind: "issue".into(), repo: t.repo.clone(), number: t.number, title: t.title.clone(), stage: "run".into(), since: t.started, ..Default::default() }));
            out.extend(self.queue.lock().unwrap().items.iter().map(|i| Busy { id: i.id.clone(), kind: if i.kind == "issue" { "issue" } else { "review" }.into(), repo: i.repo.clone(), number: i.number, title: i.title.clone(), stage: "queue".into(), since: i.at, ..Default::default() }));
        }
        out.extend(self.works().into_iter().filter(|w| !w.is_over() && !matches!(w.stage, Stage::Opened | Stage::Nothing) && !(last && w.busy())).map(|w| Busy { id: w.id.clone(), kind: "agent".into(), repo: w.repo.clone(), number: w.issue, title: w.title.clone(), head: String::new(), stage: json!(w.stage).as_str().unwrap_or("").into(), since: w.created, pull: w.pr_number, files: w.files.iter().take(60).cloned().collect() }));
        out.retain(|b| room.has(&b.repo));
        out
    }
    /// The program closes. What was reserved is free again, so that nobody has to wait for it.
    pub async fn leave(&self) {
        let (me, device) = (self.me(), self.book().device);
        let open: Vec<Review> = self.reviews.lock().unwrap().values().filter(|r| r.work.is_empty() && !r.head.is_empty()).cloned().collect();
        for room in self.book().rooms {
            for r in open.iter().filter(|r| room.has(&r.repo)) {
                self.teams.release(&room, &r.repo, r.number, &r.head).await;
            }
            let _ = self.teams.say(&room, &me, &device, self.busy(&room, true)).await;
        }
    }
    pub fn gather_soon(&self) {
        self.gather.notify_one();
    }

    fn keep_room(&self, name: &str, repos: Vec<String>) -> anyhow::Result<()> {
        {
            let mut b = self.book.lock().unwrap();
            // A repository is shared with one team, or nobody could say whose word counts.
            b.rooms.iter_mut().filter(|r| !r.name.eq_ignore_ascii_case(name)).for_each(|r| r.repos.retain(|x| !repos.contains(x)));
            match b.rooms.iter_mut().find(|r| r.name.eq_ignore_ascii_case(name)) {
                Some(r) => r.repos = repos,
                None => b.rooms.push(Room { name: name.into(), repos }),
            }
            b.save()?;
        }
        self.gather.notify_one();
        Ok(())
    }
    /// Makes a private repository for a new team.
    pub async fn make_team(&self, name: &str, repos: Vec<String>) -> anyhow::Result<String> {
        let room = team::make(name).await?;
        self.keep_room(&room, repos)?;
        Ok(room)
    }
    pub async fn join_team(&self, room: &str, invite: u64, repos: Vec<String>) -> anyhow::Result<String> {
        let slug = Slug::parse(room)?;
        if invite > 0 {
            team::accept(invite).await?;
        }
        let room = team::check(&slug).await?;
        self.keep_room(&room, repos)?;
        Ok(room)
    }
    pub fn share_repos(&self, room: &str, repos: Vec<String>) -> anyhow::Result<()> {
        let old = self.a_room(room)?;
        old.repos.iter().filter(|r| !repos.contains(r)).for_each(|r| self.teams.forget(None, r));
        self.keep_room(room, repos)
    }
    /// Leaves a team on this computer. Its repository stays, because it belongs to the others too.
    pub async fn leave_team(&self, room: &str) -> anyhow::Result<()> {
        let old = self.a_room(room)?;
        let _ = self.teams.say(&old, &self.me(), &self.book().device, vec![]).await;
        old.repos.iter().for_each(|r| self.teams.forget(Some(&old.name), r));
        self.teams.forget(Some(&old.name), "");
        let mut b = self.book.lock().unwrap();
        b.rooms.retain(|r| r.name != old.name);
        b.save()?;
        drop(b);
        (self.sink)(News::Teams { teams: self.teams() });
        Ok(())
    }
    pub async fn team_members(&self, room: &str) -> anyhow::Result<team::Members> {
        team::members(&self.a_room(room)?).await
    }
    /// Passes something on to a teammate.
    pub async fn hand_over(&self, repo: &str, number: u64, kind: &str, title: &str, to: &str, text: &str) -> anyhow::Result<()> {
        let room = self.room_of(repo).context("This repository isn't shared with a team.")?;
        let n = Note { id: ghost_core::util::id("n"), from: self.me(), to: to.into(), kind: kind.into(), repo: repo.into(), number, title: title.into(), text: text.into(), at: now_ms() };
        self.teams.hand_over(&room, n).await?;
        (self.sink)(News::Teams { teams: self.teams() });
        Ok(())
    }
    /// Done with something that was handed over, or taken back.
    pub async fn put_down(&self, id: &str) -> anyhow::Result<()> {
        for room in self.book().rooms {
            self.teams.put_down(&room, id).await?;
        }
        (self.sink)(News::Teams { teams: self.teams() });
        Ok(())
    }

    /// What has become of the pull requests that agents wrote.
    async fn follow_works(&self) {
        for w in self.works().into_iter().filter(|w| w.pr_number > 0 && !w.is_over() && !w.busy()) {
            let open = self.now.lock().unwrap().iter().find(|n| n.name == w.repo).and_then(|n| n.pulls.iter().find(|p| p.number == w.pr_number).cloned());
            let p = match open {
                Some(p) => p,
                // Not among the newest open ones, so it is asked for alone.
                None => match (Slug::parse(&w.repo), w.pr_number) { (Ok(s), n) => match gh::pull_page(&s, n).await { Ok(p) => p.pull, Err(_) => continue }, _ => continue },
            };
            if p.state == "open" {
                let news = if w.stage != Stage::Opened { "" } else if p.decision == "changes" && !p.answered() { "Changes are asked for" } else if p.checks == "bad" { "Its checks fail" } else if p.conflicts { "It conflicts with its base branch" } else if p.decision == "approved" { "Approved" } else { "" };
                if news != w.pr_news || p.checks != w.pr_checks {
                    let _ = self.note_work(&w.id, |w| (w.pr_news, w.pr_checks) = (news.into(), p.checks.clone()));
                }
                continue;
            }
            let _ = self.finish_work(&w, &p.state).await;
        }
    }

    /// The pull request is merged or closed. The copy goes, unless somebody has left something in it that GitHub doesn't have.
    async fn finish_work(&self, w: &Work, how: &str) -> anyhow::Result<()> {
        let dir = PathBuf::from(&w.dir);
        let mut notes = w.notes.clone();
        if dir.is_dir() {
            let m = Mirror { slug: Slug::parse(&w.repo)?, dir: dir.clone() };
            let pushed = if w.pushed.is_empty() { &w.head } else { &w.pushed };
            let clean = git(&dir, &["status", "--porcelain"]).await?.trim().is_empty() && m.commit("HEAD").await? == *pushed;
            if clean {
                self.drop_copy(w).await?;
            } else {
                notes.push("There are changes in the agent's copy that were never pushed, so it stays until you throw it away.".into());
            }
        }
        self.change_work(&w.id, |w| {
            (w.stage, w.over, w.over_at, w.notes) = (Stage::Opened, how.into(), now_ms(), notes);
            (w.pr_news, w.pr_checks) = Default::default();
            w.error.clear();
        })?;
        Ok(())
    }

    /// Starts reviews of new pull requests where the user has switched that on. Each one once, and a few at a time.
    fn review_new(self: &Arc<Self>) {
        let own = self.book().own;
        if !own.values().any(|o| o.auto) || self.start(&self.choices().review_model).is_err() {
            return;
        }
        let now = self.now.lock().unwrap().clone();
        let new = now.iter().filter_map(|n| own.get(&n.name).filter(|o| o.auto).map(|o| (n, o.since))).flat_map(|(n, since)| n.pulls.iter().filter(move |p| !p.draft && watch::ms(&p.created) > since).map(move |p| (n, p)));
        let waits = self.queue().items;
        for (n, p) in new.filter(|(n, p)| self.review_of(&n.name, p.number).is_none() && !waits.iter().any(|i| i.is("pull", &n.name, p.number))).take(3) {
            if let Ok(s) = Slug::parse(&n.name) {
                let _ = self.want_review(&s, p.number, &p.title, Wish::default());
            }
        }
    }

    pub fn inbox(&self) -> Vec<Need> {
        let (now, reviews, works, book) = (self.now.lock().unwrap().clone(), self.all_reviews(), self.works(), self.book());
        let me = book.repos.first().map(|r| r.viewer.clone()).unwrap_or_default();
        let asks: Vec<String> = works.iter().filter(|w| !w.rp_waiting.is_empty() || (w.busy() && !w.session.is_empty() && self.engine.snapshot(&w.session).is_ok_and(|s| s["asks"].as_array().is_some_and(|a| !a.is_empty())))).map(|w| w.id.clone()).collect();
        let notes: Vec<Note> = self.teams().into_iter().flat_map(|t| t.notes).collect();
        watch::needs(&now, &reviews, &works, &me, &asks, &notes, &book.aside)
    }
    /// Puts something out of the inbox until it changes.
    pub fn put_aside(&self, keys: &[String]) -> anyhow::Result<()> {
        let all = self.inbox();
        let mut b = self.book.lock().unwrap();
        for n in all.iter().filter(|n| keys.contains(&n.key())) {
            b.aside.insert(n.key(), n.stamp());
        }
        b.save()
    }

    /// Asks GitHub for a newer version, and tells the window about it.
    pub async fn check_update(&self) -> anyhow::Result<Option<Update>> {
        let u = update::newest().await?;
        *self.update.lock().unwrap() = u.clone();
        if let Some(update) = u.clone() {
            (self.sink)(News::Update { update });
        }
        Ok(u)
    }
    /// The newer version that was found, if any.
    pub fn update(&self) -> Option<Update> {
        self.update.lock().unwrap().clone()
    }
    /// Gets its installer. Nothing is started yet.
    pub async fn get_update(&self) -> anyhow::Result<PathBuf> {
        let u = self.update().context("There is no newer version.")?;
        let _hold = self.updating.lock().await;
        update::download(&u, |part| (self.sink)(News::UpdatePart { part })).await
    }

    // ---- space on the drive

    pub async fn storage(&self) -> Use {
        let names: Vec<(String, String)> = self.works().iter().map(|w| (w.id.clone(), format!("{} (#{} in {})", w.title, w.issue, w.repo))).collect();
        tokio::task::spawn_blocking(move || storage::measure(&names)).await.unwrap_or_default()
    }

    /// Deletes what nobody needs any more. `now` also takes what would otherwise stay a while, and returns how many bytes went.
    pub async fn tidy(&self, now: bool) -> u64 {
        let _hold = self.cleaning.lock().await;
        let before = if now { self.storage().await.total } else { 0 };
        let day = 86_400_000;
        let _ = tokio::task::spawn_blocking(|| storage::sweep(store::has_work)).await;
        if now {
            self.follow_works().await;
        }
        for w in self.works().into_iter().filter(|w| !w.busy()) {
            if w.is_over() && w.over_at < now_ms() - 30 * day && !PathBuf::from(&w.dir).is_dir() {
                let _ = self.discard(&w.id).await;
            } else if !w.dir.is_empty() && PathBuf::from(&w.dir).is_dir() && (now || w.updated < now_ms() - day) {
                let _ = storage::drop_builds(&PathBuf::from(&w.dir)).await;
            }
        }
        // Opinions about things that were decided long ago.
        let old = now_ms() - 180 * day;
        let gone: Vec<String> = self.reviews.lock().unwrap().values().filter(|r| r.work.is_empty() && r.state != State::Running && r.started < old).map(|r| r.id.clone()).collect();
        gone.iter().for_each(|g| self.drop_review(g));
        self.triages.lock().unwrap().retain(|k, t| { let gone = t.state != State::Running && t.started < old; if gone { store::drop_triage(&k.0, k.1) } !gone });
        self.talks.lock().unwrap().retain(|k, t| { let gone = t.turns.last().is_none_or(|t| t.state != State::Running && t.at < old); if gone { store::drop_talk(&k.0, k.1) } !gone });
        // Rules from a time when each agent's folder had its own.
        let repos: Vec<String> = self.book().repos.iter().map(|r| r.name.clone()).collect();
        let _ = self.engine.update_settings(|s| s.allowed_commands.retain(|k, _| k == "*" || !k.contains([':', '\\'])));

        let used: Vec<String> = self.works().iter().filter(|w| PathBuf::from(&w.dir).is_dir()).map(|w| w.repo.to_lowercase()).collect();
        for (name, _) in storage::clones() {
            let Ok(slug) = Slug::parse(&name) else { continue };
            let m = Mirror::at(&slug);
            if !repos.iter().any(|r| r.eq_ignore_ascii_case(&name)) && !used.contains(&name.to_lowercase()) {
                let idle = Mirror::last_used(&m.dir).and_then(|t| t.elapsed().ok()).is_none_or(|a| a > Duration::from_secs(7 * 86_400));
                if now || idle {
                    let _ = m.delete().await;
                }
            } else {
                m.tidy().await;
            }
        }
        self.engine.clean_undo().await;
        let _ = tokio::task::spawn_blocking(media::tidy).await;
        self.make_room(&used).await;
        if now { before.saturating_sub(self.storage().await.total) } else { 0 }
    }

    /// Keeps to the limit the user has set. Clones go first, the one that wasn't used for the longest time before the others, since they can be fetched again.
    async fn make_room(&self, used: &[String]) {
        let limit = self.choices().space as u64 * 1_000_000_000;
        if limit == 0 {
            return;
        }
        let mut total = self.storage().await.total;
        let mut clones: Vec<_> = storage::clones().into_iter().filter(|(n, _)| !used.contains(&n.to_lowercase())).map(|(n, p)| (Mirror::last_used(&p), n, p)).collect();
        clones.sort();
        // The newest one stays in any case. It would only be fetched again.
        clones.pop();
        for (_, n, p) in clones {
            if total <= limit {
                return;
            }
            let size = storage::size(&p);
            if let Ok(s) = Slug::parse(&n) {
                if Mirror::at(&s).delete().await.is_ok() {
                    total = total.saturating_sub(size);
                }
            }
        }
        if total > limit {
            let _ = tokio::task::spawn_blocking(|| media::trim(100_000_000)).await;
        }
    }

    // ---- sending to GitHub

    fn signed(&self, body: &str) -> String {
        let b = body.trim();
        if b.is_empty() || !self.choices().signature { b.into() } else { format!("{b}{SIGNED}") }
    }

    fn note_sent(&self, slug: &Slug, number: u64, what: &str, url: &str) {
        let sent = Sent { what: what.into(), at: now_ms(), url: url.into() };
        if let Some(mut r) = self.review_of(&slug.to_string(), number) {
            // Somebody decided with a teammate's review in front of them, so an own one wasn't needed. It is kept here with what became of it.
            if !r.by.is_empty() && !r.by.eq_ignore_ascii_case(&self.me()) && r.whole() {
                let (tokens, cost) = self.worth(None);
                spend::save("team", &format!("{}#{}@{}", r.repo, r.number, r.head), tokens, cost);
            }
            r.sent.push(sent.clone());
            self.tell_review(&r);
            let _ = store::save_review(&r);
        }
        let t = self.triages.lock().unwrap().get(&(slug.to_string(), number)).cloned();
        if let Some(mut t) = t {
            t.sent.push(sent);
            self.tell_triage(&t);
            let _ = store::save_triage(&t);
        }
    }

    /// The user's decision about a pull request.
    pub async fn reply(&self, slug: &Slug, number: u64, r: Reply) -> anyhow::Result<String> {
        // An approval may say nothing. Then nothing is added to it either.
        let body = self.signed(&r.body);
        if r.choice == Choice::Decline {
            let url = post::close(slug, number, &body, "").await?;
            self.note_sent(slug, number, "declined", &url);
            return Ok(url);
        }
        let files = if r.remarks.is_empty() { Arc::new(Change { base: String::new(), files: vec![] }) } else { self.pull_diff(slug, number, &r.base, &r.head).await? };
        let url = post::review(slug, number, &r.head, r.choice, &body, &r.remarks, &files.files).await?;
        self.note_sent(slug, number, match r.choice { Choice::Approve => "approved", Choice::RequestChanges => "changes", _ => "commented" }, &url);
        Ok(url)
    }
    /// Returns what went wrong after the merge, if anything did. `branch` is deleted when it isn't empty.
    pub async fn merge(&self, slug: &Slug, number: u64, head: &str, how: &str, branch: &str) -> anyhow::Result<String> {
        let repo = self.repo(slug).await?;
        ensure!(branch != repo.branch, "The main branch is never deleted.");
        post::merge(slug, number, head, how).await?;
        self.note_sent(slug, number, "merged", "");
        self.nudge.notify_one();
        if branch.is_empty() {
            return Ok(String::new());
        }
        Ok(post::drop_branch(slug, branch).await.err().map(|e| format!("The branch {branch} couldn't be deleted. {e}")).unwrap_or_default())
    }
    pub async fn reopen(&self, slug: &Slug, number: u64) -> anyhow::Result<()> {
        post::reopen(slug, number).await?;
        self.note_sent(slug, number, "reopened", "");
        Ok(())
    }
    /// Starts checks that haven't run.
    pub async fn start_checks(&self, slug: &Slug, number: u64, head: &str, again: bool) -> anyhow::Result<()> {
        // It is closed for a moment, and nobody may take that for the end of it, or an agent's work would be put away.
        let _hold = if again { Some(self.looking.lock().await) } else { None };
        crate::idle::start(slug, number, head, again).await
    }
    pub async fn comment(&self, slug: &Slug, number: u64, body: &str) -> anyhow::Result<String> {
        let url = post::comment(slug, number, &self.signed(body)).await?;
        self.note_sent(slug, number, "commented", &url);
        Ok(url)
    }
    pub async fn close_issue(&self, slug: &Slug, number: u64, body: &str, reason: &str) -> anyhow::Result<()> {
        let url = post::close(slug, number, &self.signed(body), reason).await?;
        self.note_sent(slug, number, "closed", &url);
        Ok(())
    }

    /// Findings as remarks on lines.
    pub fn remark(f: &Finding) -> Value {
        let fix = if f.fix.is_empty() { String::new() } else { format!("\n\n{}", f.fix) };
        json!({"path": f.path, "line": f.line, "end": f.end, "text": format!("**{}**\n\n{}{fix}", f.title.trim_end_matches('.'), f.explain)})
    }

    /// Services the Ghost app has a key for and this one doesn't.
    pub fn from_ghost(&self) -> Vec<Value> {
        let s = self.engine.settings();
        ghost_core::services::known().filter(|k| !k.keyless && !s.usable(&k.id) && ghost_core::config::Settings::ghost_key(k).is_some()).map(|k| json!({"id": k.id, "name": k.name})).collect()
    }
    pub async fn take_from_ghost(&self, id: &str) -> anyhow::Result<String> {
        let service = ghost_core::services::find(id).ok_or_else(|| anyhow!("There is no such service."))?;
        let key = ghost_core::config::Settings::ghost_key(&service).ok_or_else(|| anyhow!("Ghost has no key for {}.", service.name))?;
        self.engine.connect(service, &key).await
    }
}

/// What a work changes. Once its pull request is open it can take in the base branch, and that isn't part of the change.
async fn work_range(w: &Work, m: &Mirror) -> anyhow::Result<Range> {
    let head = m.commit("HEAD").await?;
    if w.pr_number > 0 {
        if let Ok(r) = m.range(&format!("refs/remotes/origin/{}", w.base), &head).await {
            return Ok(r);
        }
    }
    Ok(Range { onto: w.from.clone(), base: w.from.clone(), head })
}

/// Merges the base branch into the copy without committing, and returns the files that conflict.
async fn begin_merge(m: &Mirror, dir: &Path, base: &str) -> anyhow::Result<Vec<String>> {
    // The name also stands behind the marks of a conflict, so it is the short one.
    let onto = format!("origin/{base}");
    m.fill(&[&m.commit(&onto).await?]).await?;
    if let Err(e) = git(dir, &["merge", "--no-commit", "--no-ff", "-q", &onto]).await {
        ensure!(git(dir, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).await.is_ok(), "The branch {base} couldn't be merged. {e}");
    }
    let files = git(dir, &["diff", "--name-only", "--diff-filter=U", "-z"]).await?;
    Ok(files.split('\0').filter(|f| !f.is_empty()).map(String::from).collect())
}

/// Commits what the agent changed. Nothing to commit is fine.
async fn commit(w: &Work) -> anyhow::Result<()> {
    let dir = PathBuf::from(&w.dir);
    git(&dir, &["add", "-A"]).await?;
    let merging = git(&dir, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).await.is_ok();
    if !merging && git(&dir, &["status", "--porcelain"]).await?.trim().is_empty() {
        return Ok(());
    }
    if merging {
        let found = crate::proc::run("git", Some(&dir), &["diff", "--cached", "--check"], None, crate::proc::QUICK).await?;
        let marks: Vec<String> = String::from_utf8_lossy(&found.out).lines().filter(|l| l.contains("conflict marker")).take(10).map(String::from).collect();
        ensure!(marks.is_empty(), "There are still marks of a conflict in the files:\n{}", marks.join("\n"));
    }
    let title = if w.pr_number > 0 && !w.more_title.is_empty() { w.more_title.clone() } else if w.pr_title.is_empty() { format!("Work on issue {}", w.issue) } else { w.pr_title.clone() };
    let r = crate::proc::run("git", Some(&dir), &["commit", "-q", "-m", &title], None, crate::proc::LONG).await?;
    if !r.ok && (r.err.contains("tell me who you are") || r.err.contains("empty ident")) {
        bail!("Git doesn't know who you are yet. Run these once in a terminal, with your own details: git config --global user.name \"Your Name\" and git config --global user.email \"you@example.com\".");
    }
    r.text().map(|_| ())
}
