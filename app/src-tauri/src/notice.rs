//! Tells the user outside of the window that something is finished or needs an answer.

use crate::App;
use patrol_core::ghost_core::engine::Kind;
use patrol_core::review::{Choice, State};
use patrol_core::work::Stage;
use patrol_core::News;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, UserAttentionType};

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Notice {
    pub title: String,
    pub text: String,
    /// Where a click leads: a pull request, or the session or id of a claimed work.
    pub repo: String,
    pub number: u64,
    pub work: String,
    pub session: String,
}

/// What was said already. The same news comes again whenever a detail changes.
#[derive(Default)]
pub struct Told(Mutex<HashMap<String, String>>);

impl Told {
    pub fn worth(&self, n: &News) -> Option<Notice> {
        let (key, state, notice) = match n {
            News::Review { review: r } if r.work.is_empty() && r.by.is_empty() => {
                let title = match (r.state, r.verdict.as_ref().map(|v| v.choice)) {
                    (State::Failed, _) => "A review didn't work out",
                    (State::Done, _) if !r.error.is_empty() => "A review is only half finished",
                    (State::Done, Some(Choice::Approve)) => "The AI would approve this",
                    (State::Done, Some(Choice::RequestChanges)) => "The AI would ask for changes",
                    (State::Done, Some(Choice::Decline)) => "The AI would decline this",
                    (State::Done, _) => "The AI would only comment",
                    _ => "",
                };
                (r.id.clone(), format!("{:?}", r.state), Notice { title: title.into(), text: format!("#{} {}", r.number, r.title), repo: r.repo.clone(), number: r.number, ..Default::default() })
            }
            News::Work { work: w } => {
                let title = match w.stage {
                    Stage::Ready if w.pr_number > 0 => "An agent has answered",
                    Stage::Ready => "An agent's work is ready",
                    Stage::Stopped if !w.rp_waiting.is_empty() => "River Pilot needs your answer",
                    Stage::Failed => "An agent couldn't go on",
                    Stage::Nothing => "An agent found nothing to change",
                    _ => "",
                };
                let text = if !w.rp_waiting.is_empty() { w.rp_waiting.clone() } else { w.title.clone() };
                (w.id.clone(), format!("{:?}:{}", w.stage, w.rp_waiting), Notice { title: title.into(), text, repo: w.repo.clone(), work: w.id.clone(), ..Default::default() })
            }
            News::Agent { event } => match &event.kind {
                Kind::Ask { ask } => (ask.id.clone(), String::new(), Notice { title: "An agent has a question".into(), text: ask.title.clone(), session: event.session.clone(), ..Default::default() }),
                _ => return None,
            },
            // Several can come at once. Each is told, one after the other.
            News::Teams { teams } => {
                let told = self.0.lock().unwrap();
                let Some(n) = teams.iter().flat_map(|t| t.notes.iter().filter(|n| n.to.eq_ignore_ascii_case(&t.me))).find(|n| !told.contains_key(&n.id)) else { return None };
                (n.id.clone(), String::new(), Notice { title: format!("{} handed something to you", n.from), text: format!("#{} {}", n.number, n.title), repo: n.repo.clone(), number: n.number, ..Default::default() })
            }
            // Without a place to go, a click opens the page about the update.
            News::Update { update: u } => ("update".into(), u.version.clone(), Notice { title: format!("PullPatrol {} is out", u.version), text: "See what is new, and install it with one click.".into(), ..Default::default() }),
            _ => return None,
        };
        let before = self.0.lock().unwrap().insert(key, state.clone());
        (before.as_deref() != Some(&state) && !notice.title.is_empty()).then_some(notice)
    }
}

pub fn show(app: &AppHandle, n: Notice) {
    let Some(w) = app.get_webview_window("main") else { return };
    if w.is_focused().unwrap_or(false) {
        return;
    }
    // The tests read them from a file instead of having them pop up, unless they ask for "windows".
    let to = std::env::var("PULLPATROL_NOTICES").ok();
    if let Some(to) = to.as_ref().filter(|t| *t != "windows") {
        use std::io::Write;
        let file = std::fs::OpenOptions::new().create(true).append(true).open(to);
        let _ = file.and_then(|mut f| writeln!(f, "{}", json!(n)));
        return;
    }
    if to.is_none() && std::env::var("PULLPATROL_QUIET").is_ok() {
        return;
    }
    let _ = w.request_user_attention(Some(UserAttentionType::Informational));
    if app.try_state::<App>().is_some_and(|a| a.patrol.choices().notify) {
        #[cfg(windows)]
        toast(app, n);
    }
}

#[cfg(windows)]
fn toast(app: &AppHandle, n: Notice) {
    use tauri_winrt_notification::Toast;
    // Windows only shows notifications of programs it knows, and it learns them from the shortcut the installer makes.
    let installed = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("uninstall.exe").is_file())).unwrap_or(false);
    let id = if installed { app.config().identifier.clone() } else { Toast::POWERSHELL_APP_ID.into() };
    let app = app.clone();
    let go = n.clone();
    let shown = Toast::new(&id).title(&n.title).text1(&n.text).on_activated(move |_| {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
        let _ = app.emit("goto", &go);
        Ok(())
    });
    let _ = shown.show();
}

#[cfg(test)]
mod tests {
    use super::*;
    use patrol_core::review::Review;
    use patrol_core::work::Work;

    #[test]
    fn says_each_thing_once() {
        let told = Told::default();
        let review = |state| News::Review { review: Box::new(Review { id: "r".into(), number: 4, title: "T".into(), state, ..Default::default() }) };
        assert!(told.worth(&review(State::Running)).is_none());
        assert_eq!(told.worth(&review(State::Done)).unwrap().text, "#4 T");
        assert!(told.worth(&review(State::Done)).is_none());
        // The reviewers of an agent's work report to the agent.
        assert!(told.worth(&News::Review { review: Box::new(Review { work: "w".into(), state: State::Done, ..Default::default() }) }).is_none());
        let work = |stage| News::Work { work: Box::new(Work { id: "w".into(), stage, ..Default::default() }) };
        assert!(told.worth(&work(Stage::Ready)).is_some() && told.worth(&work(Stage::Ready)).is_none());
        let mut new = patrol_core::update::Update::default();
        new.version = "0.3.0".into();
        let update = News::Update { update: new };
        assert!(told.worth(&update).is_some_and(|n| n.title == "PullPatrol 0.3.0 is out") && told.worth(&update).is_none());
        assert!(told.worth(&work(Stage::Working)).is_none() && told.worth(&work(Stage::Ready)).is_some());
        let waiting = News::Work { work: Box::new(Work { id: "wr".into(), stage: Stage::Stopped, rp_waiting: "Choose A?".into(), ..Default::default() }) };
        let n = told.worth(&waiting).unwrap();
        assert_eq!((n.title.as_str(), n.text.as_str()), ("River Pilot needs your answer", "Choose A?"));
        assert!(told.worth(&waiting).is_none());
    }
}
