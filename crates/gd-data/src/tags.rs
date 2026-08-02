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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tag_lines() {
        let content = "\u{feff}tagTest01=Hello World\r\ntagTest02=With = equals\nnotatag=skipped\nTAGTest03=Upper\n\n";
        let tags = parse_tags(content);
        assert_eq!(
            tags,
            vec![
                ("tagTest01".to_string(), "Hello World".to_string()),
                ("tagTest02".to_string(), "With = equals".to_string()),
                ("TAGTest03".to_string(), "Upper".to_string()),
            ]
        );
    }
}
