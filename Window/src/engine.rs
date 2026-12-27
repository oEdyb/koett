//! Talks to the Koett app through its command line, off the drawing thread.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use rune::Waker;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Reload,
    /// Saves these settings, as JSON.
    Set(String),
    Delete(String),
    Versions(String),
    Retranscribe {
        id: String,
        model: Option<String>,
        reformat: bool,
    },
    Restore {
        id: String,
        version_id: Option<i64>,
    },
    Fix {
        id: String,
        wrong: String,
        right: String,
        sure: bool,
    },
    Microphones,
    Models,
    UseModel(String),
    DownloadModel(String),
    CancelModel(String),
    Start,
    Stop,
    Cancel,
    File(PathBuf),
}

impl Ask {
    fn words(&self) -> Vec<String> {
        let words: &[&str] = match self {
            Ask::Reload => &["settings-reload"],
            Ask::Set(changes) => &["settings-set", changes],
            Ask::Delete(id) => &["history-delete", id],
            Ask::Versions(id) => &["history-versions", id],
            Ask::Retranscribe {
                id,
                model,
                reformat,
            } => {
                let mut out = vec!["history-retranscribe".into(), id.clone()];
                if *reformat {
                    out.push("--reformat".into());
                } else if let Some(model) = model {
                    out.push("--model".into());
                    out.push(model.clone());
                }
                return out;
            }
            Ask::Restore { id, version_id } => {
                let mut out = vec!["history-restore".into(), id.clone()];
                if let Some(vid) = version_id {
                    out.push(vid.to_string());
                }
                return out;
            }
            Ask::Fix {
                id,
                wrong,
                right,
                sure: false,
            } => &["fix-word", id, wrong, right],
            Ask::Fix {
                id,
                wrong,
                right,
                sure: true,
            } => &["fix-word", id, wrong, right, "--confirm"],
            Ask::Microphones => &["microphones"],
            Ask::Models => &["models"],
            Ask::UseModel(id) => &["model-use", id],
            Ask::DownloadModel(id) => &["model-download", id],
            Ask::CancelModel(id) => &["model-cancel", id],
            Ask::Start => &["start"],
            Ask::Stop => &["stop"],
            Ask::Cancel => &["cancel"],
            Ask::File(path) => return vec!["transcribe-file".into(), path.display().to_string()],
        };
        words.iter().map(|w| w.to_string()).collect()
    }
}

/// What the app heard just now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Voice {
    pub recording: bool,
    pub seconds: f32,
    pub level: f32,
}

pub enum News {
    Answer(Ask, Value),
    Voice(Voice),
}

pub struct Engine {
    program: Option<PathBuf>,
    tell: Sender<News>,
    heard: Receiver<News>,
    wake: Option<Waker>,
}

const RETRY: Duration = Duration::from_secs(3);

impl Engine {
    /// `KOETT_ENGINE` names the app to talk to; without it nothing is ever run.
    pub fn new() -> Self {
        let (tell, heard) = channel();
        Engine {
            program: std::env::var_os("KOETT_ENGINE").map(PathBuf::from),
            tell,
            heard,
            wake: None,
        }
    }

    pub fn on(&self) -> bool {
        self.program.is_some()
    }

    pub fn news(&self) -> Vec<News> {
        self.heard.try_iter().collect()
    }

    pub fn ask(&self, what: Ask) {
        let Some(program) = self.program.clone() else {
            return;
        };
        let (tell, wake) = (self.tell.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let answer = run(&program, &what.words());
            if tell.send(News::Answer(what, answer)).is_ok()
                && let Some(wake) = wake
            {
                wake();
            }
        });
    }

    /// Runs a command before going on, for when the window is about to be gone.
    pub fn ask_now(&self, what: &Ask) {
        if let Some(program) = &self.program {
            run(program, &what.words());
        }
    }

    /// Starts following what the app hears.
    pub fn listen(&mut self, wake: Waker) {
        self.wake = Some(wake.clone());
        let Some(program) = self.program.clone() else {
            return;
        };
        let tell = self.tell.clone();
        std::thread::spawn(move || {
            while follow(&program, &tell, &wake) {
                std::thread::sleep(RETRY);
            }
        });
    }
}

fn run(program: &PathBuf, words: &[String]) -> Value {
    let failed = |error: String| serde_json::json!({ "ok": false, "error": error });
    match Command::new(program)
        .args(words)
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => {
            let said = String::from_utf8_lossy(&out.stdout);
            match said
                .lines()
                .last()
                .and_then(|line| serde_json::from_str(line).ok())
            {
                Some(value) => value,
                None if out.status.success() => serde_json::json!({ "ok": true }),
                None => failed(String::from_utf8_lossy(&out.stderr).trim().to_string()),
            }
        }
        Err(e) => failed(format!("Koett did not start: {e}")),
    }
}

/// Follows one `watch` stream to its end; false once the window is gone.
fn follow(program: &PathBuf, tell: &Sender<News>, wake: &Waker) -> bool {
    let Ok(mut child) = Command::new(program)
        .arg("watch")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return true;
    };
    let mut open = true;
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let number = |k: &str| v[k].as_f64().unwrap_or(0.0) as f32;
            let voice = Voice {
                recording: v["state"] == "recording",
                seconds: number("seconds"),
                level: number("level"),
            };
            open = tell.send(News::Voice(voice)).is_ok();
            if !open {
                break;
            }
            wake();
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    open && tell.send(News::Voice(Voice::default())).is_ok()
}
