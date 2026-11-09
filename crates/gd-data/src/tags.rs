/// Parse `tagKEY=value` lines from a Grim Dawn localization blob.
///
/// Mirrors IAGD's `Decompress.GetTags`: only lines whose key starts with
/// `tag` (case-insensitive) are kept.
pub fn parse_tags(content: &str) -> Vec<(String, String)> {
    content
        .lines()
        .filter_map(|line| {
            let line = line.trim().trim_start_matches('\u{feff}').trim();
            if line.is_empty() || !line.to_ascii_lowercase().starts_with("tag") {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            let key = key.trim();
            if key.is_empty() {
                return None;
            }
            Some((key.to_string(), value.to_string()))
        })
        .collect()
}
