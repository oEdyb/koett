/// niri lists every screen cast; elsewhere there is no way to ask, so words show.
pub(super) fn screen_shared() -> bool {
    if std::env::var_os("NIRI_SOCKET").is_none() {
        return false;
    }
    let output = std::process::Command::new("niri")
        .args(["msg", "--json", "casts"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let casts = serde_json::from_slice::<serde_json::Value>(&output.stdout);
            !matches!(casts, Ok(serde_json::Value::Array(list)) if list.is_empty())
        }
        _ => true,
    }
}
