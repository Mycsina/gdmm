use serde::{Deserialize, Serialize};

pub const STORAGE_KEY: &str = "gdmm.gui.settings.v1";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub game_dir: String,
    pub save_path: String,
    pub transfer_path: String,
    pub gdia_path: String,
    pub envelope_path: String,
    pub owned_sources: bool,
}

impl Settings {
    pub fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        storage
            .and_then(|storage| eframe::get_value(storage, STORAGE_KEY))
            .unwrap_or_default()
    }

    pub fn store(&self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORAGE_KEY, self);
        storage.flush();
    }
}
