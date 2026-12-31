//! Checks on the page itself: it loads nothing from elsewhere and sends nothing.
//!
//! Reference: Req: SEC-007, WEB-002, plans/20261230_215228_e200-sim-parallel-build.md

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn web() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web")
}

/// The files the page is made of. `pkg` is generated and may be absent.
fn sources() -> Vec<(PathBuf, String)> {
    let mut files = vec![web().join("index.html"), web().join("style.css")];
    for dir in ["js", "pkg"] {
        let Ok(entries) = fs::read_dir(web().join(dir)) else {
            assert_eq!(dir, "pkg");
            println!("NOT RUN for web/pkg: it was not built");
            continue;
        };
        files.extend(
            entries
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|x| x == "js")),
        );
    }
    files
        .into_iter()
        .map(|p| {
            let text = fs::read_to_string(&p).unwrap();
            (p, text)
        })
        .collect()
}

/// The quoted strings that follow `before`.
fn quoted<'a>(text: &'a str, before: &str) -> Vec<&'a str> {
    text.split(before)
        .skip(1)
        .filter_map(|t| t.split_once('"').map(|(s, _)| s))
        .collect()
}

#[test]
fn nothing_comes_from_another_host() {
    for (path, text) in sources() {
        for scheme in [
            "http://", "https://", "ws://", "wss://", "\"//", "'//", "url(", "@import",
        ] {
            assert!(!text.contains(scheme), "{} has {scheme}", path.display());
        }
    }
}

#[test]
fn every_import_is_a_file_of_the_page() {
    let mut seen = 0;
    for (path, text) in sources() {
        let dir = path.parent().unwrap();
        let mut names = quoted(&text, " from \"");
        names.extend(quoted(&text, "new URL(\""));
        if path.ends_with("index.html") {
            names.extend(quoted(&text, "src=\""));
            names.extend(quoted(&text, "rel=\"stylesheet\" href=\""));
        }
        for name in names {
            seen += 1;
            let found = dir.join(name).exists() || name.contains("/pkg/");
            assert!(found, "{} imports {name}", path.display());
        }
    }
    assert!(seen > 15, "only {seen} imports were found");
}

#[test]
fn the_page_has_no_way_to_send_data() {
    let own = sources()
        .into_iter()
        .filter(|(p, _)| !p.components().any(|c| c.as_os_str() == "pkg"));
    for (path, text) in own {
        for api in [
            "fetch(",
            "XMLHttpRequest",
            "WebSocket",
            "sendBeacon",
            "EventSource",
            "RTCPeer",
            "importScripts",
            "innerHTML",
        ] {
            assert!(!text.contains(api), "{} uses {api}", path.display());
        }
    }
    let page = fs::read_to_string(web().join("index.html")).unwrap();
    for rule in [
        "default-src 'none'",
        "connect-src 'self'",
        "form-action 'none'",
    ] {
        assert!(page.contains(rule), "the content policy lacks {rule}");
    }
}

#[test]
fn every_element_the_code_uses_exists_once() {
    let page = fs::read_to_string(web().join("index.html")).unwrap();
    let ids = quoted(&page, " id=\"");
    let unique: BTreeSet<&str> = ids.iter().copied().collect();
    assert_eq!(ids.len(), unique.len(), "an id is used twice");
    for (path, text) in sources() {
        let mut used = quoted(&text, "$(\"");
        used.extend(quoted(&text, "onSubmit(\""));
        for id in used {
            assert!(unique.contains(id), "{} uses #{id}", path.display());
        }
    }
    let mut targets = quoted(&page, "aria-controls=\"");
    targets.extend(quoted(&page, "aria-labelledby=\""));
    for target in targets {
        assert!(unique.contains(target), "#{target} is missing");
    }
}
