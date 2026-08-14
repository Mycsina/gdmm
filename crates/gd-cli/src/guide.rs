//! `gdmm guide`: print the player guide's workflow sections from the
//! embedded copy of docs/user-guide.md (the single source of truth). Each
//! topic maps to one or more of the guide's `##`-level sections.

/// One guide topic and the section headings it prints.
pub const TOPICS: [(&str, &[&str]); 5] = [
    ("optimize", &["Optimize your current build"]),
    ("stash", &["Search with your stash"]),
    ("search", &["Constrained search"]),
    ("names", &["Finding names"]),
    (
        "results",
        &["Understanding results", "What the numbers mean"],
    ),
];

const GUIDE: &str = include_str!("../../../docs/user-guide.md");

/// The section text for a topic, `None` for an unknown topic.
pub fn section(topic: &str) -> Option<String> {
    let wanted = TOPICS.iter().find(|(name, _)| *name == topic)?.1;
    let mut out = String::new();
    for (heading, body) in sections() {
        if wanted.contains(&heading) {
            out.push_str("## ");
            out.push_str(heading);
            out.push('\n');
            out.push_str(body.trim_end());
            out.push('\n');
        }
    }
    Some(out)
}

/// The topic overview printed by `gdmm guide` with no topic: what the
/// guide covers, one line per topic.
pub fn overview() -> String {
    let mut out = String::from(
        "The gdmm player guide (docs/user-guide.md) covers the main player \
         workflows. Pick a topic with `gdmm guide <topic>`:\n\n",
    );
    for (name, headings) in TOPICS {
        out.push_str(&format!(
            "  {name:<9} {}\n",
            headings
                .iter()
                .map(|h| h.to_lowercase())
                .collect::<Vec<_>>()
                .join(" + ")
        ));
    }
    out.push_str("\nUnknown topics are rejected with the topic list.\n");
    out
}

/// The topic names, for the unknown-topic error message.
pub fn topic_names() -> Vec<&'static str> {
    TOPICS.iter().map(|(name, _)| *name).collect()
}

/// Split the guide into `(heading, body)` pairs at `## `-level headings.
fn sections() -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut heading: Option<&'static str> = None;
    let mut body = String::new();
    for line in GUIDE.lines() {
        if let Some(h) = line.trim_start().strip_prefix("## ") {
            if let Some(prev) = heading.take() {
                out.push((prev, std::mem::take(&mut body)));
            }
            heading = Some(h.trim_end());
        } else if heading.is_some() {
            body.push_str(line);
            body.push('\n');
        }
    }
    if let Some(prev) = heading {
        out.push((prev, body));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_has_non_empty_sections() {
        for (name, _) in TOPICS {
            let text = section(name).unwrap();
            assert!(text.trim().len() > 50, "topic {name} too short");
        }
    }

    #[test]
    fn unknown_topics_are_none() {
        assert!(section("nope").is_none());
        assert!(section("").is_none());
    }

    #[test]
    fn results_topic_covers_both_result_sections() {
        let text = section("results").unwrap();
        assert!(text.contains("Understanding results"));
        assert!(text.contains("What the numbers mean"));
    }

    #[test]
    fn overview_lists_all_topics() {
        let text = overview();
        for (name, _) in TOPICS {
            assert!(text.contains(name), "overview missing {name}");
        }
    }
}
