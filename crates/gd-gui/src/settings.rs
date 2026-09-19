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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemoryStorage(HashMap<String, String>);

    impl eframe::Storage for MemoryStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }

        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_owned(), value);
        }

        fn flush(&mut self) {}
    }

    #[test]
    fn settings_round_trip_and_corruption_falls_back() {
        let expected = Settings {
            game_dir: "/game".into(),
            save_path: "/save/player.gdc".into(),
            owned_sources: true,
            ..Default::default()
        };
        let mut storage = MemoryStorage::default();
        expected.store(&mut storage);
        assert_eq!(Settings::load(Some(&storage)), expected);

        storage.0.insert(STORAGE_KEY.into(), "not json".into());
        assert_eq!(Settings::load(Some(&storage)), Settings::default());
    }
}
