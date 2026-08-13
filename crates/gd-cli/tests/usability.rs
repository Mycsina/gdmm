//! Integration tests for the usability layer: shell completions and the
//! `guide` command. Neither touches the game data, so these run fast and
//! need no installed Grim Dawn.

use std::process::Command;

fn gdmm() -> Command {
    Command::new(env!("CARGO_BIN_EXE_gd-cli"))
}

#[test]
fn completions_generate_scripts_for_every_shell() {
    for (shell, header) in [
        ("zsh", "#compdef gdmm"),
        ("bash", "_gdmm() {"),
        ("fish", "# Print an optspec for argparse"),
    ] {
        let out = gdmm().arg("completions").arg(shell).output().unwrap();
        assert!(out.status.success(), "{shell} completions failed");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            text.starts_with(header),
            "{shell} completions start with {header:?}, got {:?}",
            &text[..text.len().min(80)]
        );
        assert!(
            text.contains("search"),
            "{shell} completions lack \"search\""
        );
    }
}

#[test]
fn guide_topics_print_their_sections() {
    for topic in ["optimize", "stash", "search", "names", "results"] {
        let out = gdmm().arg("guide").arg(topic).output().unwrap();
        assert!(out.status.success(), "guide {topic} failed");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.trim().is_empty(), "guide {topic} printed nothing");
    }
}

#[test]
fn guide_without_a_topic_prints_the_topic_list() {
    let out = gdmm().arg("guide").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    for topic in ["optimize", "stash", "search", "names", "results"] {
        assert!(text.contains(topic), "guide overview lacks {topic}");
    }
}

#[test]
fn guide_rejects_unknown_topics_and_lists_them() {
    let out = gdmm().arg("guide").arg("bogus").output().unwrap();
    assert!(!out.status.success());
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(text.contains("unknown guide topic"), "{text}");
    for topic in ["optimize", "stash", "search", "names", "results"] {
        assert!(
            text.contains(topic),
            "unknown-topic error lacks {topic}: {text}"
        );
    }
}
