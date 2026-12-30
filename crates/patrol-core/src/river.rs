//! Minimal wrapper around the `river-pilot` CLI for running claimed issues in River Pilot threads.

use anyhow::{anyhow, bail, ensure, Context};
use ghost_core::util::clip;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[derive(Debug, PartialEq, Eq)]
pub struct Started {
    pub thread_id: String,
    pub request_id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done {
        thread_id: String,
        reply: String,
    },
    NeedsYou {
        thread_id: String,
        request_id: String,
        message: String,
    },
    Timeout {
        thread_id: String,
        request_id: String,
    },
    Unreachable {
        thread_id: String,
        request_id: String,
        error: String,
    },
}
pub fn exe() -> PathBuf {
    if let Some(p) = std::env::var_os("PULLPATROL_RIVER_PILOT").filter(|v| !v.is_empty()) {
        let pb = PathBuf::from(p);
        if pb.components().count() == 1 {
            if let Some(found) = find_name_on_path(&pb.to_string_lossy()) {
                return found;
            }
        }
        return pb;
    }
    if let Some(found) = find_name_on_path("river-pilot") {
        return found;
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        for parts in [
            &["River Pilot", "river-pilot.exe"][..],
            &["Programs", "River Pilot", "river-pilot.exe"][..],
        ] {
            let candidate = parts.iter().fold(base.clone(), |p, s| p.join(s));
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from("river-pilot")
}

fn find_name_on_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .flat_map(|d| [d.join(format!("{name}.exe")), d.join(name)])
        .find(|f| f.is_file())
}

pub async fn start_thread(
    cwd: &Path,
    title: &str,
    key: &str,
    prompt: &str,
) -> anyhow::Result<Started> {
    start_thread_with(&exe(), cwd, title, key, prompt).await
}

pub async fn send_message(
    thread_id: &str,
    key: &str,
    prompt: &str,
    steer: bool,
) -> anyhow::Result<String> {
    send_message_with(&exe(), thread_id, key, prompt, steer).await
}

pub async fn wait_request(
    thread_id: &str,
    request_id: &str,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> anyhow::Result<Option<Outcome>> {
    wait_request_with(&exe(), thread_id, request_id, timeout_secs, cancel).await
}

pub async fn stop_thread(thread_id: &str) -> anyhow::Result<()> {
    stop_thread_with(&exe(), thread_id).await
}

async fn start_thread_with(
    bin: &Path,
    cwd: &Path,
    title: &str,
    key: &str,
    prompt: &str,
) -> anyhow::Result<Started> {
    let cwd_s = cwd.to_string_lossy();
    let args = [
        "cli", "thread", "new", "--cwd", &cwd_s, "--title", title, "--key", key, "--json", "-",
    ];
    let (code, out, err) = run_cli(bin, &args, Some(prompt.as_bytes()), None).await?;
    let Some(code) = code else { bail!("Stopped.") };
    if code != 0 {
        bail!("{}", cli_error(code, &out, &err));
    }
    let v = parse_json(&out).context("River Pilot returned invalid JSON for thread new")?;
    let thread_id = req_str(&v, "threadId")?;
    let request_id = req_str(&v, "requestId")?;
    Ok(Started {
        thread_id,
        request_id,
    })
}

async fn send_message_with(
    bin: &Path,
    thread_id: &str,
    key: &str,
    prompt: &str,
    steer: bool,
) -> anyhow::Result<String> {
    let mut args = vec!["cli", "thread", "send", thread_id];
    if steer {
        args.push("--steer");
    }
    args.extend(["--key", key, "--json", "-"]);
    let (code, out, err) = run_cli(bin, &args, Some(prompt.as_bytes()), None).await?;
    let Some(code) = code else { bail!("Stopped.") };
    if code != 0 {
        bail!("{}", cli_error(code, &out, &err));
    }
    let v = parse_json(&out).context("River Pilot returned invalid JSON for thread send")?;
    req_str(&v, "requestId")
}

async fn wait_request_with(
    bin: &Path,
    thread_id: &str,
    request_id: &str,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> anyhow::Result<Option<Outcome>> {
    let timeout_s = timeout_secs.max(1).to_string();
    let args = [
        "cli",
        "thread",
        "wait",
        thread_id,
        request_id,
        "--timeout",
        &timeout_s,
        "--json",
    ];
    let (code, out, err) = run_cli(bin, &args, None, Some(cancel)).await?;
    let Some(code) = code else { return Ok(None) };
    match code {
        0 => {
            let v =
                parse_json(&out).context("River Pilot returned invalid JSON for thread wait")?;
            let reply = v["reply"].as_str().unwrap_or("").to_string();
            let tid = v["threadId"].as_str().unwrap_or(thread_id).to_string();
            Ok(Some(Outcome::Done {
                thread_id: tid,
                reply,
            }))
        }
        2 => {
            let message = need_message(&out, &err, thread_id);
            Ok(Some(Outcome::NeedsYou {
                thread_id: thread_id.into(),
                request_id: request_id.into(),
                message,
            }))
        }
        3 => Ok(Some(Outcome::Timeout {
            thread_id: thread_id.into(),
            request_id: request_id.into(),
        })),
        69 => Ok(Some(Outcome::Unreachable {
            thread_id: thread_id.into(),
            request_id: request_id.into(),
            error: cli_error(code, &out, &err),
        })),
        _ => bail!("{}", cli_error(code, &out, &err)),
    }
}

async fn stop_thread_with(bin: &Path, thread_id: &str) -> anyhow::Result<()> {
    let args = ["cli", "thread", "stop", thread_id, "--json"];
    let (code, out, err) = run_cli(bin, &args, None, None).await?;
    let Some(code) = code else { return Ok(()) };
    ensure!(code == 0, "{}", cli_error(code, &out, &err));
    Ok(())
}

async fn run_cli(
    bin: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    cancel: Option<&CancellationToken>,
) -> anyhow::Result<(Option<i32>, String, String)> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(args)
        .env("NO_COLOR", "1")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(ghost_core::util::NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            anyhow!("River Pilot CLI wasn't found at {}. Install River Pilot or set PULLPATROL_RIVER_PILOT.", bin.display())
        } else {
            e.into()
        }
    })?;
    let feed = child
        .stdin
        .take()
        .zip(input.map(<[u8]>::to_vec))
        .map(|(mut pipe, data)| {
            tokio::spawn(async move {
                let _ = pipe.write_all(&data).await;
            })
        });
    let mut out_pipe = child.stdout.take().unwrap();
    let mut err_pipe = child.stderr.take().unwrap();
    let collect = async {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let (r1, r2) = tokio::join!(
            out_pipe.read_to_end(&mut out),
            err_pipe.read_to_end(&mut err)
        );
        r1?;
        r2?;
        let status = child.wait().await?;
        if let Some(f) = feed {
            let _ = f.await;
        }
        anyhow::Ok((
            status.code(),
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        ))
    };
    match cancel {
        Some(tok) => tokio::select! {
            res = collect => res.map(|(c, o, e)| (c, o, e)),
            _ = tok.cancelled() => Ok((None, String::new(), String::new())),
        },
        None => collect.await,
    }
}

fn parse_json(raw: &str) -> anyhow::Result<Value> {
    let text = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        return Ok(v);
    }
    let last = text
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(text);
    Ok(serde_json::from_str::<Value>(last)?)
}

fn req_str(v: &Value, key: &str) -> anyhow::Result<String> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .ok_or_else(|| anyhow!("River Pilot reply didn't include {key}."))
}

fn need_message(out: &str, err: &str, fallback_thread: &str) -> String {
    if let Ok(v) = parse_json(out) {
        for field in ["question", "approval"] {
            let item = &v[field];
            if !item.is_null() {
                let tid = item["threadId"]
                    .as_str()
                    .or_else(|| v["threadId"].as_str())
                    .unwrap_or(fallback_thread);
                let text = [
                    "prompt", "question", "text", "title", "summary", "command", "reason",
                    "message",
                ]
                .iter()
                .find_map(|k| item[*k].as_str().filter(|s| !s.trim().is_empty()))
                .map(|s| clip(s.trim(), 500))
                .unwrap_or_else(|| clip(&item.to_string(), 500));
                let kind = if field == "approval" {
                    "approval"
                } else {
                    "answer"
                };
                return format!(
                    "River Pilot needs your {kind} in thread {}: {text}",
                    short_id(tid)
                );
            }
        }
        if let Some(msg) = v["message"].as_str().filter(|s| !s.trim().is_empty()) {
            return format!(
                "River Pilot needs you in thread {}: {}",
                short_id(fallback_thread),
                clip(msg.trim(), 500)
            );
        }
    }
    let raw = if !err.trim().is_empty() {
        err.trim()
    } else {
        out.trim()
    };
    if raw.is_empty() {
        format!(
            "River Pilot needs you in thread {}.",
            short_id(fallback_thread)
        )
    } else {
        format!(
            "River Pilot needs you in thread {}: {}",
            short_id(fallback_thread),
            clip(raw, 500)
        )
    }
}

fn cli_error(code: i32, out: &str, err: &str) -> String {
    if let Ok(v) = parse_json(out) {
        let msg = v["error"]
            .as_str()
            .or_else(|| v["error"]["message"].as_str())
            .or_else(|| v["message"].as_str())
            .or_else(|| v["reply"].as_str())
            .filter(|s| !s.trim().is_empty());
        if let Some(m) = msg {
            return format!("River Pilot error ({code}): {}", clip(m.trim(), 600));
        }
    }
    let combined = format!("{}\n{}", err.trim(), out.trim());
    let text = combined.trim();
    if text.is_empty() {
        format!("River Pilot exited with code {code}.")
    } else {
        format!("River Pilot error ({code}): {}", clip(text, 600))
    }
}

pub fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_cli() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-rp.mjs");
        std::fs::write(
            &script,
            r#"import fs from 'node:fs';
const args = process.argv.slice(2);
const readStdin = () => fs.readFileSync(0, 'utf8');
const sub = args[2];
if (args[0] !== 'cli' || args[1] !== 'thread') process.exit(64);
if (sub === 'new') {
  const prompt = readStdin();
  console.log(JSON.stringify({ threadId: 'thr_123456789', requestId: 'req_1', echo: prompt, args }));
} else if (sub === 'send') {
  const prompt = readStdin();
  if (!args.includes('--steer') && prompt === 'FAIL') {
    console.log(JSON.stringify({ error: 'daemon offline' }));
    process.exit(69);
  }
  console.log(JSON.stringify({ requestId: args.includes('--steer') ? 'req_steer' : 'req_2' }));
} else if (sub === 'wait') {
  const req = args[4];
  if (req === 'req_ok') console.log(JSON.stringify({ threadId: 'thr_123456789', reply: 'Title: Fix clock\n\nDone.' }));
  else if (req === 'req_need') { console.log(JSON.stringify({ question: { threadId: 'thr_sub99999', prompt: 'Pick option A or B?' } })); process.exit(2); }
  else if (req === 'req_timeout') process.exit(3);
  else if (req === 'req_offline') { console.log(JSON.stringify({ error: 'daemon offline' })); process.exit(69); }
  else if (req === 'req_fail') { console.log(JSON.stringify({ outcome: 'failed', reply: 'model unavailable' })); process.exit(1); }
  else if (req === 'req_hang') setTimeout(() => process.exit(0), 10000);
  else { console.error('boom'); process.exit(70); }
} else if (sub === 'stop') {
  console.log(JSON.stringify({ stopped: true }));
} else {
  process.exit(64);
}
"#,
        )
        .unwrap();
        #[cfg(windows)]
        let bin = {
            let p = dir.path().join("fake-rp.cmd");
            std::fs::write(&p, format!("@node \"{}\" %*\r\n", script.display())).unwrap();
            p
        };
        #[cfg(not(windows))]
        let bin = {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.path().join("fake-rp");
            std::fs::write(
                &p,
                format!("#!/bin/sh\nexec node \"{}\" \"$@\"\n", script.display()),
            )
            .unwrap();
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&p, perms).unwrap();
            p
        };
        (dir, bin)
    }

    #[tokio::test]
    async fn drives_thread_lifecycle_and_exit_codes() {
        let (_dir, bin) = fake_cli();
        let started =
            start_thread_with(&bin, Path::new("."), "a/b#1 Test", "work_1-start", "fix it")
                .await
                .unwrap();
        assert_eq!(
            started,
            Started {
                thread_id: "thr_123456789".into(),
                request_id: "req_1".into()
            }
        );

        let req2 = send_message_with(&bin, &started.thread_id, "k2", "follow up", false)
            .await
            .unwrap();
        assert_eq!(req2, "req_2");
        let steer = send_message_with(&bin, &started.thread_id, "k3", "note", true)
            .await
            .unwrap();
        assert_eq!(steer, "req_steer");
        let err = send_message_with(&bin, &started.thread_id, "k4", "FAIL", false)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("69") && err.contains("daemon offline"));

        let cancel = CancellationToken::new();
        assert_eq!(
            wait_request_with(&bin, "thr_123456789", "req_ok", 30, &cancel)
                .await
                .unwrap(),
            Some(Outcome::Done {
                thread_id: "thr_123456789".into(),
                reply: "Title: Fix clock\n\nDone.".into()
            })
        );
        match wait_request_with(&bin, "thr_123456789", "req_need", 30, &cancel)
            .await
            .unwrap()
            .unwrap()
        {
            Outcome::NeedsYou { message, .. } => {
                assert!(message.contains("thr_sub9") && message.contains("Pick option A or B?"))
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            wait_request_with(&bin, "thr_123456789", "req_timeout", 30, &cancel)
                .await
                .unwrap(),
            Some(Outcome::Timeout {
                thread_id: "thr_123456789".into(),
                request_id: "req_timeout".into()
            })
        );
        match wait_request_with(&bin, "thr_123456789", "req_offline", 30, &cancel)
            .await
            .unwrap()
            .unwrap()
        {
            Outcome::Unreachable { error, .. } => {
                assert!(error.contains("69") && error.contains("daemon offline"))
            }
            other => panic!("unexpected {other:?}"),
        }
        let failed = wait_request_with(&bin, "thr_123456789", "req_fail", 30, &cancel)
            .await
            .unwrap_err()
            .to_string();
        assert!(failed.contains("1") && failed.contains("model unavailable"));
        let refused = wait_request_with(&bin, "thr_123456789", "req_bad", 30, &cancel)
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains("70") && refused.contains("boom"));

        let tok = CancellationToken::new();
        let cancel_soon = tok.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            cancel_soon.cancel();
        });
        assert_eq!(
            wait_request_with(&bin, "thr_123456789", "req_hang", 30, &tok)
                .await
                .unwrap(),
            None
        );
        stop_thread_with(&bin, "thr_123456789").await.unwrap();
    }
}
