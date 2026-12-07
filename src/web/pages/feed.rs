//! `/feed.atom` (SPEC §10): newest 50 non-imported live apps by `live_at` (D11).
//! Hand-written XML (maud's void elements aren't valid XML), with every text and
//! attribute value escaped.

use crate::domain::connect;
use crate::domain::listing::{ListingRow, feed_entries};
use crate::domain::text::rfc3339;

/// Escapes text for XML element content and attribute values.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Characters XML 1.0 forbids (sanitize already strips these; belt and braces).
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn summary(r: &ListingRow) -> String {
    let c = connect::command(
        r.protocol,
        &r.host,
        r.port,
        r.ssh_user.as_deref(),
        r.uses_key_identity,
    );
    let head = r
        .tagline
        .clone()
        .unwrap_or_else(|| format!("A {} on {}.", r.kind.as_str(), r.protocol.as_str()));
    format!("{head} Connect: {}", c.copy)
}

/// The feed document. `base_url` has no trailing slash. `now` is used for `<updated>` only
/// when there are no entries.
pub fn atom(rows: &[ListingRow], base_url: &str, now: i64) -> String {
    let entries = feed_entries(rows);
    let updated = entries.first().and_then(|r| r.live_at).unwrap_or(now);
    let e = xml_escape;
    let mut x = String::new();
    x.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    x.push_str("<feed xmlns=\"http://www.w3.org/2005/Atom\">\n");
    x.push_str("  <title>tty.directory: new listings</title>\n");
    x.push_str("  <subtitle>Every live app you can ssh or telnet into. New listings as they go live.</subtitle>\n");
    x.push_str(&format!("  <id>{}/</id>\n", e(base_url)));
    x.push_str(&format!(
        "  <link rel=\"self\" type=\"application/atom+xml\" href=\"{}/feed.atom\"/>\n",
        e(base_url)
    ));
    x.push_str(&format!(
        "  <link rel=\"alternate\" type=\"text/html\" href=\"{}/\"/>\n",
        e(base_url)
    ));
    x.push_str(&format!("  <updated>{}</updated>\n", rfc3339(updated)));
    x.push_str("  <author><name>tty.directory</name></author>\n");
    x.push_str("  <rights>Listing data: CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/)</rights>\n");
    for r in entries {
        let url = format!("{base_url}/a/{}", r.slug);
        let at = rfc3339(r.live_at.unwrap_or(now));
        x.push_str("  <entry>\n");
        x.push_str(&format!(
            "    <title type=\"text\">{}</title>\n",
            e(&r.name)
        ));
        x.push_str(&format!("    <id>{}</id>\n", e(&url)));
        x.push_str(&format!(
            "    <link rel=\"alternate\" type=\"text/html\" href=\"{}\"/>\n",
            e(&url)
        ));
        x.push_str(&format!("    <published>{at}</published>\n"));
        x.push_str(&format!("    <updated>{at}</updated>\n"));
        x.push_str(&format!(
            "    <category term=\"{}\"/>\n",
            e(r.kind.as_str())
        ));
        x.push_str(&format!(
            "    <summary type=\"text\">{}</summary>\n",
            e(&summary(r))
        ));
        x.push_str("  </entry>\n");
    }
    x.push_str("</feed>\n");
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes() {
        assert_eq!(
            xml_escape("<a href=\"x\">&'</a>\u{1}"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&apos;&lt;/a&gt;"
        );
    }
}
