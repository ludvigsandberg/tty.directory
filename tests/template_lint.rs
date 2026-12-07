//! CLAUDE.md / SPEC §14.2: templates escape by default, no raw HTML from data, no inline
//! scripts or styles (CSP). Greps the web code and static files for the escape hatches.

use std::path::Path;

fn files(dir: &Path, ext: &str, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, ext, out);
        } else if p.extension().is_some_and(|x| x == ext) {
            out.push(p);
        }
    }
}

#[test]
fn no_raw_html_or_inline_code_in_templates() {
    // Templates live in src/web. (Elsewhere, e.g. validate.rs tests, these strings appear
    // legitimately as rejected input.)
    let mut rs = Vec::new();
    files(Path::new("src/web"), "rs", &mut rs);
    assert!(rs.len() >= 3, "expected template files under src/web");
    let mut bad = Vec::new();
    for f in rs {
        let text = std::fs::read_to_string(&f).unwrap();
        let rel = f.to_string_lossy().replace('\\', "/");
        for (n, line) in text.lines().enumerate() {
            let at = format!("{}:{}", f.display(), n + 1);
            // D35's one exception, in exactly one place: the JSON-LD data block in the page
            // shell, fed only by `findability::json_ld` (which escapes `<`, `>` and `&`).
            if rel == "src/web/pages/layout.rs"
                && line.trim_start()
                    == r#"script type="application/ld+json" { (maud::PreEscaped(ld)) }"#
            {
                continue;
            }
            if line.contains("PreEscaped") {
                bad.push(format!("{at}: PreEscaped (raw HTML)"));
            }
            if line.contains(" style=") || line.contains("style {") {
                bad.push(format!("{at}: inline style"));
            }
            // In maud, an element starts its line: every `script` element must load a src.
            let t = line.trim_start();
            if (t.starts_with("script ") || t.starts_with("script{")) && !t.contains("src=") {
                bad.push(format!("{at}: inline script"));
            }
            for handler in [
                "onclick=",
                "onload=",
                "onerror=",
                "onchange=",
                "oninput=",
                "javascript:",
            ] {
                if line.contains(handler) {
                    bad.push(format!("{at}: {handler}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn static_files_have_no_external_urls() {
    // D13: no third-party scripts, fonts or CDNs.
    let mut all = Vec::new();
    for ext in ["css", "js", "svg"] {
        files(Path::new("static"), ext, &mut all);
    }
    for f in all {
        let text = std::fs::read_to_string(&f).unwrap();
        for needle in ["http://", "https://", "//fonts.", "@import"] {
            let hits: Vec<&str> = text
                .lines()
                .filter(|l| l.contains(needle) && !l.contains("www.w3.org/2000/svg"))
                .collect();
            assert!(hits.is_empty(), "{}: {needle} in {hits:?}", f.display());
        }
    }
}
