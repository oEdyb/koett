use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const RECHECK: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(super) struct LivePhrase {
    phrase: String,
    visible_until: Option<Instant>,
}

impl LivePhrase {
    pub(super) fn visible(&mut self, phrase: String, now: Instant) -> String {
        self.check(phrase, now, private)
    }

    fn check(&mut self, phrase: String, now: Instant, private: impl FnOnce() -> bool) -> String {
        if self.phrase != phrase || self.visible_until.is_some_and(|until| now >= until) {
            self.phrase = phrase;
            self.visible_until = (!self.phrase.is_empty() && private()).then_some(now + RECHECK);
        }
        // Never replay a suppressed phrase when sharing ends.
        if self.visible_until.is_some() {
            self.phrase.clone()
        } else {
            String::new()
        }
    }
}

fn private() -> bool {
    let Some(socket) = std::env::var_os("NIRI_SOCKET") else {
        return true;
    };
    UnixStream::connect(socket)
        .and_then(no_casts)
        .unwrap_or(false)
}

fn no_casts(mut socket: UnixStream) -> std::io::Result<bool> {
    let timeout = Some(Duration::from_millis(60));
    socket.set_write_timeout(timeout)?;
    socket.set_read_timeout(timeout)?;
    socket.write_all(b"\"Casts\"\n")?;
    let mut line = String::new();
    BufReader::new(socket).read_line(&mut line)?;
    let reply: serde_json::Value = serde_json::from_str(&line)?;
    Ok(reply["Ok"]["Casts"].as_array().is_some_and(Vec::is_empty))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_during_a_pause_clears_the_current_phrase_until_new_speech() {
        let mut live = LivePhrase::default();
        let now = Instant::now();
        assert_eq!(live.check("one".into(), now, || true), "one");
        assert_eq!(live.check("one".into(), now + RECHECK, || false), "");
        assert_eq!(live.check("one".into(), now + RECHECK * 2, || true), "");
        assert_eq!(live.check("two".into(), now + RECHECK * 2, || true), "two");
    }

    #[test]
    fn only_a_confirmed_empty_cast_list_allows_words_on_niri() {
        for (line, allowed) in [
            (r#"{"Ok":{"Casts":[]}}"#, true),
            (r#"{"Ok":{"Casts":[{}]}}"#, false),
            (r#"{"Err":"unavailable"}"#, false),
            ("bad reply", false),
        ] {
            let (query, mut server) = UnixStream::pair().unwrap();
            writeln!(server, "{line}").unwrap();
            assert_eq!(no_casts(query).unwrap_or(false), allowed);
        }
    }
}
