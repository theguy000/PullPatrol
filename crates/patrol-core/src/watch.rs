//! What needs the user, across all repositories.

use crate::gh::{Issue, Now, Pull};
use crate::review::{pick, Choice, Review, State};
use crate::team::Note;
use crate::work::{Stage, Work};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Need {
    /// What there is to do. "agents" wait for a word, something was "handed" over, a pull request waits for a decision ("decide"), for another look ("back"), to be fixed ("yours") or to be merged ("merge"), somebody waits for an answer ("answers"), or it is "new"
    pub group: String,
    /// "pull", "issue" or "work"
    pub kind: String,
    pub repo: String,
    pub number: u64,
    /// The claimed work, if it is about one.
    pub work: String,
    pub title: String,
    /// Why it is here, in a few words.
    pub why: String,
    /// The same as one word, for the sign in front of it.
    pub state: String,
    /// Something is wrong, and not only waiting.
    pub bad: bool,
    pub draft: bool,
    /// How its checks stand: "ok", "bad", "run" or nothing.
    pub checks: String,
    /// What the AI recommends about the newest version. Empty without a review of it.
    pub ai: Option<Choice>,
    pub who: String,
    pub avatar: String,
    /// When it last changed, in milliseconds.
    pub at: i64,
    /// What was handed over, if it was, and the words that came with it.
    pub note: String,
    pub text: String,
}

impl Need {
    /// What it is about, and its state. One that was put aside comes back when the state changes.
    pub fn key(&self) -> String {
        format!("{}#{}{}", self.repo, self.number, self.work)
    }
    pub fn stamp(&self) -> String {
        format!("{}:{}", self.at, self.why)
    }
}

pub fn ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.timestamp_millis()).unwrap_or(0)
}
fn of_the_project(role: &str) -> bool {
    matches!(role, "OWNER" | "MEMBER" | "COLLABORATOR")
}

/// Why something needs the user: the part of the inbox, the state (the window has a sign for each), the words, and whether something is wrong.
type Why = (&'static str, &'static str, String, bool);

fn commits(n: Option<usize>) -> String {
    match n { Some(1) => "1 new commit".into(), Some(n) if n > 0 => format!("{n} new commits"), _ => "new commits".into() }
}
fn big(s: String) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Why a pull request needs its author, if it does.
fn own(p: &Pull, can_push: bool, review: Option<&Review>) -> Option<Why> {
    let yours = |state, why: &str, bad| Some(("yours", state, why.to_string(), bad));
    let ai = review.filter(|r| r.state == State::Done && !p.draft);
    let likes = |r: &Review| r.verdict.as_ref().is_some_and(|v| v.choice == Choice::Approve);
    if p.decision == "changes" && !p.answered() {
        yours("changes", &p.wanted().map_or("Changes are asked for".into(), |w| format!("{} asked for changes", w.by)), true)
    } else if p.checks == "bad" {
        yours("checks", "Its checks fail", true)
    } else if p.conflicts {
        yours("conflict", "It conflicts with its base branch", true)
    } else if p.decision == "approved" && can_push && !p.draft && p.checks != "run" {
        Some(("merge", "merge", "Approved, ready to merge".into(), false))
    } else if let Some(r) = ai.filter(|r| r.head != p.head && !likes(r)) {
        yours("again", &format!("{} since the AI looked", big(commits(p.after(&r.head)))), false)
    } else if ai.is_some_and(|r| r.head == p.head && !likes(r) && r.verdict.is_some()) {
        yours("fix", "The AI found something to fix", false)
    } else {
        None
    }
}

fn pull(p: &Pull, can_push: bool, review: Option<&Review>) -> Option<Why> {
    if p.mine {
        return own(p, can_push, review);
    }
    // The same places as the stages of the list. With a review of this version there is something to decide, without one it has to be read first.
    let read = review.is_some_and(|r| r.state == State::Done && r.head == p.head);
    let yours = |state, why: String| Some((match state { "merge" => "merge", "back" => "delivered", "replied" => "words", _ if read => "decide", _ => "review" }, state, why, false));
    let ready = p.decision == "approved" && can_push && !matches!(p.checks.as_str(), "bad" | "run") && !p.conflicts;
    let newer = !p.reviewed.is_empty() && p.reviewed != p.head;
    // The answer to what was asked for is the news people wait for, so it comes before all else.
    if newer && p.my_word == "changes" && !p.draft {
        return yours("back", format!("{} pushed {} after your request", p.author, commits(p.after(&p.reviewed))));
    }
    if p.asked {
        return yours("asked", "Your review is asked for".into());
    }
    if p.draft {
        return None;
    }
    if !p.reviewed.is_empty() {
        return if newer {
            yours("news", format!("{} since your review", big(commits(p.after(&p.reviewed)))))
        } else if p.decision == "changes" && p.my_word == "changes" && p.last_by == p.author && p.last_at > p.my_word_at {
            yours("replied", format!("{} answered your request", p.author))
        } else if ready {
            yours("merge", "Approved, ready to merge".into())
        } else {
            None
        };
    }
    if ready {
        return yours("merge", "Approved, ready to merge".into());
    }
    if p.decision == "approved" {
        return None;
    }
    match review {
        Some(r) if r.state == State::Done && r.sent.is_empty() => if r.head != p.head {
            Some(("new", "again", format!("{} since the AI looked", big(commits(p.after(&r.head)))), false))
        } else {
            yours("decide", if r.by.is_empty() { "Your AI has read it".into() } else { format!("The AI of {} has read it", r.by) })
        },
        Some(_) => None,
        None if can_push && p.decision != "changes" => Some(("new", "new", "Nobody has looked at it yet".into(), false)),
        None => None,
    }
}

fn issue(i: &Issue, can_push: bool, me: &str) -> Option<(&'static str, String)> {
    if i.mine {
        return (!i.last_by.is_empty() && i.last_by != me).then(|| ("answers", format!("{} has answered you", i.last_by)));
    }
    if !can_push || !i.assignees.is_empty() && !i.assignees.iter().any(|a| a == me) {
        return None;
    }
    if i.last_by.is_empty() {
        return Some(("new", "No answer yet".into()));
    }
    (i.last_by != me && !of_the_project(&i.last_role)).then(|| ("answers", format!("{} wrote last", i.last_by)))
}

/// `me` is the signed-in account. `asks` are the works whose agent waits for an answer. `aside` is what the user put away, with its state then.
pub fn needs(now: &[Now], reviews: &[Review], works: &[Work], me: &str, asks: &[String], notes: &[Note], aside: &BTreeMap<String, String>) -> Vec<Need> {
    let mut out = vec![];
    for w in works {
        let why = if asks.contains(&w.id) || !w.rp_waiting.is_empty() {
            ("question", if w.rp_waiting.is_empty() { "The agent has a question" } else { w.rp_waiting.as_str() }, false)
        } else {
            match w.stage {
                Stage::Ready if w.pr_number > 0 => ("ready", "Has new commits for its pull request", false),
                Stage::Ready => ("ready", "Its work is ready for you", false),
                Stage::Nothing => ("nothing", "Found nothing to change", false),
                Stage::Failed => ("failed", "The agent couldn't go on", true),
                _ => continue,
            }
        };
        out.push(Need { group: "agents".into(), state: why.0.into(), kind: "work".into(), repo: w.repo.clone(), number: w.issue, work: w.id.clone(), title: w.title.clone(), why: why.1.into(), bad: why.2, at: w.updated, ..Default::default() });
    }
    // What was handed over is with somebody else, until they are done with it.
    let given = |repo: &str, number: u64| notes.iter().any(|x| x.from.eq_ignore_ascii_case(me) && !x.to.eq_ignore_ascii_case(me) && x.number == number && x.repo.eq_ignore_ascii_case(repo));
    for x in notes.iter().filter(|x| x.to.eq_ignore_ascii_case(me)) {
        // What is closed by now is off the table.
        let there = now.iter().find(|n| n.name.eq_ignore_ascii_case(&x.repo));
        let pull = there.and_then(|n| n.pulls.iter().find(|p| p.number == x.number));
        if there.is_none_or(|n| n.whole && if x.kind == "pull" { pull.is_none() } else { !n.issues.iter().any(|i| i.number == x.number) && n.issues.len() < 50 }) {
            continue;
        }
        out.push(Need { group: "handed".into(), state: "handed".into(), kind: x.kind.clone(), repo: there.map(|n| n.name.clone()).unwrap_or_default(), number: x.number, title: pull.map_or(x.title.clone(), |p| p.title.clone()), why: format!("{} handed it to you", x.from), who: x.from.clone(), draft: pull.is_some_and(|p| p.draft), checks: pull.map(|p| p.checks.clone()).unwrap_or_default(), at: x.at, note: x.id.clone(), text: x.text.clone(), ..Default::default() });
    }
    let handed: Vec<(String, u64)> = out.iter().filter(|n| n.group == "handed").map(|n| (n.repo.clone(), n.number)).collect();
    for n in now {
        let can_push = matches!(n.permission.as_str(), "ADMIN" | "MAINTAIN" | "WRITE");
        for p in &n.pulls {
            let by = works.iter().find(|w| w.repo == n.name && w.pr_number == p.number);
            if by.is_some_and(|w| w.stage != Stage::Opened) || handed.contains(&(n.name.clone(), p.number)) || given(&n.name, p.number) {
                continue;
            }
            let review = pick(reviews.iter().filter(|r| r.repo == n.name && r.number == p.number && r.work.is_empty()), &p.head);
            let Some((group, state, why, bad)) = pull(p, can_push, review) else { continue };
            let ai = review.filter(|r| r.state == State::Done && r.head == p.head).and_then(|r| r.verdict.as_ref()).map(|v| v.choice);
            out.push(Need { group: group.into(), kind: if by.is_some() { "work" } else { "pull" }.into(), repo: n.name.clone(), number: p.number, work: by.map(|w| w.id.clone()).unwrap_or_default(), title: p.title.clone(), why, state: state.into(), bad, draft: p.draft, checks: p.checks.clone(), ai, who: p.author.clone(), avatar: p.avatar.clone(), at: ms(&p.updated), ..Default::default() });
        }
        for i in &n.issues {
            // An agent or a pull request takes care of it already.
            if !i.pulls.is_empty() || handed.contains(&(n.name.clone(), i.number)) || given(&n.name, i.number) || works.iter().any(|w| w.repo == n.name && w.issue == i.number && !w.is_over()) {
                continue;
            }
            let Some((group, why)) = issue(i, can_push, me) else { continue };
            out.push(Need { group: group.into(), kind: "issue".into(), repo: n.name.clone(), number: i.number, title: i.title.clone(), why, state: if group == "new" { "new" } else { "answer" }.into(), who: i.author.clone(), avatar: i.avatar.clone(), at: ms(&i.updated), ..Default::default() });
        }
    }
    out.retain(|n| aside.get(&n.key()).is_none_or(|s| *s != n.stamp()));
    out.sort_by_key(|n| (["agents", "handed", "decide", "delivered", "words", "review", "yours", "merge", "answers", "new"].iter().position(|g| *g == n.group), std::cmp::Reverse(n.at)));
    out
}

/// Whether `there` is a later version than `here`. Both like "1.4.0", with or without a "v".
pub fn newer(there: &str, here: &str) -> bool {
    let parts = |s: &str| s.trim().trim_start_matches('v').split(['.', '-', '+']).map_while(|p| p.parse::<u64>().ok()).collect::<Vec<_>>();
    // A version still in the making, such as 1.0.0-beta, isn't offered.
    !there.contains('-') && !parts(there).is_empty() && parts(there) > parts(here)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gh::Word;

    #[test]
    fn finds_what_needs_somebody() {
        let p = |n: u64, f: fn(&mut Pull)| { let mut p = Pull { number: n, head: "b".into(), author: "piet".into(), updated: "2026-12-26T10:00:00Z".into(), ..Default::default() }; f(&mut p); p };
        let i = |n: u64, f: fn(&mut Issue)| { let mut i = Issue { number: n, author: "joan".into(), ..Default::default() }; f(&mut i); i };
        let now = Now {
            name: "a/b".into(),
            whole: false,
            permission: "WRITE".into(),
            pulls: vec![p(1, |_| {}), p(2, |p| p.draft = true), p(3, |p| p.asked = true), p(4, |p| p.reviewed = "a".into()), p(5, |p| p.reviewed = "b".into()), p(6, |p| (p.mine, p.checks) = (true, "bad".into())), p(7, |_| {}), p(8, |p| p.mine = true), p(9, |p| (p.mine, p.decision) = (true, "approved".into())), p(10, |p| (p.reviewed, p.my_word, p.decision) = ("a".into(), "changes".into(), "changes".into())), p(11, |p| (p.reviewed, p.my_word, p.decision) = ("b".into(), "changes".into(), "changes".into())), p(12, |p| (p.mine, p.decision, p.opinions) = (true, "changes".into(), vec![Word { by: "zoe".into(), what: "changes".into(), head: "a".into(), ..Default::default() }]))],
            issues: vec![i(20, |_| {}), i(21, |i| (i.last_by, i.last_role) = ("me".into(), "OWNER".into())), i(22, |i| (i.last_by, i.last_role) = ("joan".into(), "NONE".into())), i(23, |i| i.pulls = vec![1]), i(24, |_| {}), i(25, |i| i.assignees = vec!["ann".into()])],
        };
        let r = Review { repo: "a/b".into(), number: 7, head: "b".into(), state: State::Done, ..Default::default() };
        let works = [Work { id: "w1".into(), repo: "a/b".into(), issue: 24, stage: Stage::Ready, ..Default::default() }, Work { id: "w2".into(), repo: "a/b".into(), issue: 30, pr_number: 6, stage: Stage::Opened, ..Default::default() }];
        let list = |now: &Now, aside: &BTreeMap<String, String>| needs(std::slice::from_ref(now), std::slice::from_ref(&r), &works, "me", &[], &[], aside);
        let all = list(&now, &Default::default());
        assert_eq!(all.iter().map(|n| (n.group.as_str(), n.number)).collect::<Vec<_>>(), [("agents", 24), ("decide", 7), ("delivered", 10), ("review", 3), ("review", 4), ("yours", 6), ("merge", 9), ("answers", 22), ("new", 1), ("new", 20)]);
        assert!(all[5].kind == "work" && all[5].bad && all[5].work == "w2");
        // Whoever asked for changes is told when they come, and not before. Whoever answered with commits is left alone.
        assert_eq!((all[2].state.as_str(), all[2].why.as_str()), ("back", "piet pushed new commits after your request"));
        // What a teammate passes on is there once, with their words.
        let note = |number, kind: &str| Note { id: "n1".into(), from: "zoe".into(), to: "me".into(), kind: kind.into(), repo: "A/b".into(), number, text: "Please".into(), ..Default::default() };
        let whole = Now { whole: true, ..now.clone() };
        let handed = needs(&[whole], std::slice::from_ref(&r), &works, "me", &[], &[note(7, "pull"), note(99, "pull")], &Default::default());
        assert_eq!(handed.iter().filter(|n| n.number == 7 || n.number == 99).map(|n| (n.group.as_str(), n.why.as_str(), n.text.as_str(), n.repo.as_str())).collect::<Vec<_>>(), [("handed", "zoe handed it to you", "Please", "a/b")]);
        // What was passed on is with somebody else.
        let mine = Note { from: "me".into(), to: "zoe".into(), ..note(7, "pull") };
        assert!(!needs(std::slice::from_ref(&now), std::slice::from_ref(&r), &works, "me", &[], &[mine], &Default::default()).iter().any(|n| n.number == 7));
        // What somebody else approved can be merged too, but not while it is checked.
        let mut p1 = p(1, |p| p.decision = "approved".into());
        assert_eq!(pull(&p1, true, None).unwrap().0, "merge");
        p1.checks = "run".into();
        assert!(pull(&p1, true, None).is_none());
        // Put aside until something changes.
        let aside = BTreeMap::from([(all[8].key(), all[8].stamp())]);
        assert!(!list(&now, &aside).iter().any(|n| n.number == 1));
        let mut later = now.clone();
        later.pulls[0].updated = "2026-12-27T10:00:00Z".into();
        assert!(list(&later, &aside).iter().any(|n| n.number == 1));
        // Somebody who only reads along isn't told about everything that is new.
        later.permission = "READ".into();
        assert!(list(&later, &aside).iter().all(|n| n.group != "new"));
    }

    #[test]
    fn counts_what_came_after() {
        let c = |sha: &str| crate::gh::Commit { sha: sha.into(), ..Default::default() };
        let mut p = Pull { author: "piet".into(), head: "c".into(), reviewed: "a".into(), my_word: "changes".into(), recent: vec![c("a"), c("b"), c("c")], ..Default::default() };
        assert_eq!(pull(&p, true, None).unwrap().2, "piet pushed 2 new commits after your request");
        p.reviewed = "b".into();
        assert_eq!(pull(&p, true, None).unwrap().2, "piet pushed 1 new commit after your request");
        // Words instead of commits are an answer too.
        (p.reviewed, p.decision, p.my_word_at, p.last_by, p.last_at) = ("c".into(), "changes".into(), "2026-12-26T10:00:00Z".into(), "piet".into(), "2026-12-26T11:00:00Z".into());
        assert_eq!(pull(&p, true, None).unwrap().1, "replied");
        p.last_by = "joan".into();
        assert!(pull(&p, true, None).is_none());
    }

    #[test]
    fn river_pilot_waiting_appears_in_inbox() {
        let w = Work { id: "wrp".into(), repo: "a/b".into(), issue: 5, title: "Clock".into(), stage: Stage::Stopped, rp_thread: "thr_1".into(), rp_waiting: "River Pilot needs your answer in thread thr_1: Choose A?".into(), ..Default::default() };
        let list = needs(&[], &[], &[w], "me", &[], &[], &Default::default());
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].group.as_str(), list[0].state.as_str()), ("agents", "question"));
        assert!(list[0].why.contains("Choose A?"));
    }

    #[test]
    fn versions_are_numbers() {
        assert!(newer("v0.10.0", "0.9.3") && newer("1.0", "0.9.9") && !newer("0.1.0", "0.1.0") && !newer("v0.2.0-beta", "0.1.0") && !newer("nightly", "0.1.0"));
    }
}
