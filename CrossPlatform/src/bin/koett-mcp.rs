use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use koett_engine::history::{self, HistoryFilter, HistoryRecord};
use koett_engine::paths;
use serde_json::{Value, json};

const VERSIONS: [&str; 4] = ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26"];
const MAX_LIMIT: u64 = 100;
const MAX_MEETING_BYTES: u64 = 2 * 1024 * 1024;

struct Sources {
    history: PathBuf,
    meetings: PathBuf,
}

fn main() {
    let sources = match default_sources() {
        Ok(sources) => sources,
        Err(error) => {
            eprintln!("koett-mcp: {error}");
            std::process::exit(1);
        }
    };
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle_line(&sources, &line)
            && writeln!(out, "{reply}").and_then(|()| out.flush()).is_err()
        {
            break;
        }
    }
}

fn default_sources() -> Result<Sources, String> {
    Ok(Sources {
        history: paths::history_database()?,
        meetings: paths::meetings_directory()?,
    })
}

fn handle_line(sources: &Sources, line: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(request) => request,
        Err(error) => {
            return Some(failure(
                Value::Null,
                -32700,
                &format!("Parse error: {error}"),
            ));
        }
    };
    let id = request.get("id").cloned()?;
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => Ok(initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => call(sources, &params),
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => failure(id, code, &message),
    })
}

fn failure(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn initialize(params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = VERSIONS
        .into_iter()
        .find(|v| Some(*v) == asked)
        .unwrap_or(VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "koett", "version": env!("CARGO_PKG_VERSION") },
    })
}

fn tools() -> Value {
    let limit = json!({ "type": "integer", "minimum": 1, "maximum": MAX_LIMIT });
    let read_only = json!({ "readOnlyHint": true, "openWorldHint": false });
    json!([
        { "name": "koett_latest_dictation", "description": "Latest Koett transcripts, newest first.",
          "inputSchema": { "type": "object", "properties": { "limit": limit } }, "annotations": read_only },
        { "name": "koett_search_history", "description": "Search Koett transcripts by case-insensitive text and an optional RFC 3339 date range.",
          "inputSchema": { "type": "object", "properties": {
              "query": { "type": "string" }, "since": { "type": "string" }, "until": { "type": "string" }, "limit": limit } },
          "annotations": read_only },
        { "name": "koett_dictation_stats", "description": "Dictation counts, characters and words; meetings excluded.",
          "inputSchema": { "type": "object", "properties": {} }, "annotations": read_only },
        { "name": "koett_list_meetings", "description": "Exported meeting markdown files, newest first.",
          "inputSchema": { "type": "object", "properties": {} }, "annotations": read_only },
        { "name": "koett_read_meeting", "description": "Read one meeting by the name koett_list_meetings returned.",
          "inputSchema": { "type": "object", "properties": { "name": { "type": "string" } }, "required": ["name"] },
          "annotations": read_only },
    ])
}

fn call(sources: &Sources, params: &Value) -> Result<Value, (i64, String)> {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let empty = json!({});
    let args = match params.get("arguments") {
        None | Some(Value::Null) => Ok(&empty),
        Some(args @ Value::Object(_)) => Ok(args),
        Some(_) => Err("arguments must be an object".to_string()),
    };
    let outcome = match name {
        "koett_latest_dictation" => args.and_then(|args| search(sources, args, false)),
        "koett_search_history" => args.and_then(|args| search(sources, args, true)),
        "koett_dictation_stats" => args.and_then(|_| stats(sources)),
        "koett_list_meetings" => args.and_then(|_| list_meetings(&sources.meetings)),
        "koett_read_meeting" => args.and_then(|args| read_meeting(&sources.meetings, args)),
        _ => return Err((-32602, format!("Unknown tool: {name}"))),
    };
    Ok(match outcome {
        Ok(value) => json!({ "resultType": "complete",
            "content": [{ "type": "text", "text": value.to_string() }], "structuredContent": value }),
        Err(message) => json!({ "resultType": "complete",
            "content": [{ "type": "text", "text": message }], "isError": true }),
    })
}

fn search(sources: &Sources, args: &Value, filtered: bool) -> Result<Value, String> {
    let limit = match args.get("limit") {
        None | Some(Value::Null) => 10,
        Some(value) => value
            .as_u64()
            .filter(|limit| (1..=MAX_LIMIT).contains(limit))
            .ok_or_else(|| format!("limit must be an integer between 1 and {MAX_LIMIT}"))?,
    };
    let contains = match args.get("query").filter(|_| filtered) {
        None | Some(Value::Null) => None,
        Some(Value::String(query)) => Some(query.as_str()),
        Some(_) => return Err("query must be a string".to_string()),
    };
    let date = |key: &str| -> Result<Option<i64>, String> {
        let text = match args.get(key).filter(|_| filtered) {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::String(text)) => text,
            Some(_) => return Err(format!("{key} must be an RFC 3339 string")),
        };
        let at = time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
            .map_err(|e| format!("{key} must be RFC 3339, like 2026-12-01T00:00:00Z: {e}"))?;
        Ok(Some((at.unix_timestamp_nanos() / 1_000_000) as i64))
    };
    let filter = HistoryFilter {
        contains,
        since_ms: date("since")?,
        until_ms: date("until")?,
        limit: limit as usize,
    };
    let Some(store) = history::open_read_only(&sources.history)? else {
        return Ok(json!({ "transcripts": [] }));
    };
    let rows: Vec<Value> = store.find(&filter)?.iter().map(transcript).collect();
    Ok(json!({ "transcripts": rows }))
}

fn transcript(record: &HistoryRecord) -> Value {
    json!({ "id": record.id, "created_at_ms": record.created_at_ms, "model": record.model,
            "text": record.text, "raw_text": record.raw_text })
}

fn stats(sources: &Sources) -> Result<Value, String> {
    let stats = match history::open_read_only(&sources.history)? {
        Some(store) => store.dictation_stats()?,
        None => Default::default(),
    };
    serde_json::to_value(stats).map_err(|e| e.to_string())
}

fn list_meetings(root: &Path) -> Result<Value, String> {
    let mut meetings = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(json!({ "meetings": [] }));
        }
        Err(error) => return Err(error.to_string()),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let file = path.join("transcript.md");
        let Some(name) = meeting_name(root, &file) else {
            continue;
        };
        let modified = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        let seconds = modified
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |at| at.as_secs());
        meetings.push((seconds, name));
    }
    meetings.sort_by(|a, b| b.cmp(a));
    let rows: Vec<Value> = meetings
        .into_iter()
        .map(|(modified, name)| json!({ "name": name, "modified_unix": modified }))
        .collect();
    Ok(json!({ "meetings": rows }))
}

fn meeting_name(root: &Path, file: &Path) -> Option<String> {
    if file.extension()? != "md" || !file.is_file() {
        return None;
    }
    file.strip_prefix(root)
        .ok()?
        .to_str()
        .map(|name| name.replace('\\', "/"))
}

fn read_meeting(root: &Path, args: &Value) -> Result<Value, String> {
    let name = match args.get("name") {
        Some(Value::String(name)) if !name.is_empty() => name,
        _ => return Err("name must be a non-empty string".to_string()),
    };
    let path = safe_meeting_path(root, name)?;
    let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    if size > MAX_MEETING_BYTES {
        return Err(format!("{name} is larger than {MAX_MEETING_BYTES} bytes"));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    Ok(json!({ "name": name, "markdown": text }))
}

/// Only `<folder>/transcript.md` inside Koett's meeting bundle folder, after
/// resolving symlinks.
fn safe_meeting_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    let parts: Vec<&str> = name.split('/').collect();
    let plain = |part: &str| {
        !part.is_empty() && part != "." && part != ".." && !part.contains(['\\', ':', '\0'])
    };
    let shaped = matches!(parts.as_slice(), [folder, "transcript.md"] if plain(folder));
    let unknown = || format!("Unknown meeting {name:?}; use a name from koett_list_meetings");
    if !shaped {
        return Err(unknown());
    }
    let root = root.canonicalize().map_err(|_| unknown())?;
    let path = root.join(name).canonicalize().map_err(|_| unknown())?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err(unknown());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(name: &str) -> (Sources, PathBuf) {
        let root = std::env::temp_dir().join(format!("koett-mcp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("meetings/2026-12-01")).unwrap();
        std::fs::write(root.join("meetings/standup.md"), "# Standup").unwrap();
        std::fs::write(root.join("meetings/2026-12-01/transcript.md"), "# Bundle").unwrap();
        std::fs::write(root.join("secret.md"), "outside").unwrap();
        let sources = Sources {
            history: root.join("History.sqlite3"),
            meetings: root.join("meetings"),
        };
        (sources, root)
    }

    fn ask(sources: &Sources, request: Value) -> Value {
        handle_line(sources, &request.to_string()).unwrap()
    }

    #[test]
    fn json_rpc_handshake_lists_tools_and_rejects_unknowns() {
        let (sources, root) = sources("rpc");
        let init = ask(
            &sources,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        );
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(
            handle_line(
                &sources,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
            )
            .is_none()
        );
        let tools = ask(
            &sources,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        );
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 5);
        let missing = ask(&sources, json!({"jsonrpc":"2.0","id":3,"method":"nope"}));
        assert_eq!(missing["error"]["code"], -32601);
        let unknown = ask(
            &sources,
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"x"}}),
        );
        assert_eq!(unknown["error"]["code"], -32602);
        assert_eq!(
            handle_line(&sources, "{oops").unwrap()["error"]["code"],
            -32700
        );
        let stats = ask(
            &sources,
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"koett_dictation_stats"}}),
        );
        assert_eq!(stats["result"]["structuredContent"]["total"], 0);
        let latest = ask(
            &sources,
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"koett_latest_dictation"}}),
        );
        assert_eq!(
            latest["result"]["structuredContent"]["transcripts"],
            json!([])
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn history_tools_read_saved_transcripts() {
        let (sources, root) = sources("history");
        history::append_transcript_to(
            &sources.history,
            time::macros::datetime!(2026-12-05 10:00 UTC),
            "cohere",
            "Ship the spool today",
        )
        .unwrap();
        let call = |args: Value| {
            ask(
                &sources,
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"koett_search_history","arguments":args}}),
            )
        };
        let hit = call(json!({"query":"SPOOL","since":"2026-12-01T00:00:00Z"}));
        assert_eq!(
            hit["result"]["structuredContent"]["transcripts"][0]["text"],
            "Ship the spool today"
        );
        let miss = call(json!({"query":"spool","until":"2026-12-01T00:00:00Z"}));
        assert_eq!(
            miss["result"]["structuredContent"]["transcripts"],
            json!([])
        );
        assert_eq!(
            call(json!({"since":"yesterday"}))["result"]["isError"],
            true
        );
        for args in [
            json!({"since":123}),
            json!({"query":42}),
            json!({"limit":"10"}),
            json!({"limit":0}),
            json!({"limit":999}),
            json!([]),
        ] {
            let rejected = call(args);
            assert_eq!(rejected["result"]["isError"], true);
            assert!(rejected["result"]["structuredContent"].is_null());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn meetings_list_and_read_but_never_escape_the_folder() {
        let (sources, root) = sources("meetings");
        let listed = list_meetings(&sources.meetings).unwrap();
        let mut names: Vec<_> = listed["meetings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["2026-12-01/transcript.md"]);
        let read = read_meeting(
            &sources.meetings,
            &json!({"name":"2026-12-01/transcript.md"}),
        )
        .unwrap();
        assert_eq!(read["markdown"], "# Bundle");
        for args in [json!({}), json!({"name":""}), json!({"name":1})] {
            assert!(read_meeting(&sources.meetings, &args).is_err());
        }
        for name in [
            "standup.md",
            "../secret.md",
            "/etc/passwd",
            "..",
            "a/../../secret.md",
            "2026-12-01/../../secret.md",
            "standup.txt",
            "C:\\secret.md",
        ] {
            assert!(
                read_meeting(&sources.meetings, &json!({"name": name})).is_err(),
                "{name}"
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("secret.md"), sources.meetings.join("link.md"))
                .unwrap();
            assert!(read_meeting(&sources.meetings, &json!({"name":"link.md"})).is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
