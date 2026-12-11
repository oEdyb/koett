//! Where the pill was dragged to.
use std::cell::RefCell;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Position {
    pub(super) connector: Option<String>,
    pub(super) x: u32,
    pub(super) y: u32,
}

fn file() -> Option<std::path::PathBuf> {
    Some(
        crate::paths::settings_file()
            .ok()?
            .with_file_name("pill-position.json"),
    )
}

thread_local! {
    static STORED: RefCell<Option<Option<Position>>> = const { RefCell::new(None) };
}

pub(super) fn load() -> Option<Position> {
    STORED.with(|stored| {
        stored
            .borrow_mut()
            .get_or_insert_with(|| serde_json::from_slice(&std::fs::read(file()?).ok()?).ok())
            .clone()
    })
}

/// Reads the file again: the drawn pill was dragged.
pub(super) fn forget() {
    STORED.with(|stored| stored.take());
}

pub(super) fn save(position: &Position) {
    STORED.with(|stored| *stored.borrow_mut() = Some(Some(position.clone())));
    let result = (|| {
        let path = file().ok_or("Position directory unavailable".to_string())?;
        let parent = path.parent().ok_or("Position directory unavailable")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let temporary = path.with_extension("json.new");
        let bytes = serde_json::to_vec(position).map_err(|e| e.to_string())?;
        std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
        std::fs::rename(temporary, path).map_err(|e| e.to_string())
    })();
    if let Err(error) = result {
        eprintln!("Could not remember pill position: {error}");
    }
}
