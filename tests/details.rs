//! 0.3.6: listing details from the probe and MSSP (D56), the language filter (D57), English
//! names and editorial descriptions (D58), end to end through the database and the pages.

use std::collections::BTreeMap;

use crate::common::*;
use ttyd::db::identity::{self, Kind};
use ttyd::db::probe::record_meta;
use ttyd::domain::now;
use ttyd::probe::mssp::Meta;

async fn insert(pool: &sqlx::SqlitePool, slug: &str, name: &str, protocol: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO apps (slug, name, tagline, kind, access, protocol, host, port, state, multi_user, created_at, updated_at, live_at)
         VALUES (?, ?, 'A tagline', 'mud', 'open', ?, ? || '.example', 4000, 'live', 1, 0, 0, 0) RETURNING id",
    )
    .bind(slug)
    .bind(name)
    .bind(protocol)
    .bind(slug)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn mssp(vars: &[(&str, &str)]) -> Meta {
    let raw: BTreeMap<String, Vec<String>> = vars
        .iter()
        .map(|(k, v)| (k.to_string(), vec![v.to_string()]))
        .collect();
    Meta::from_vars(raw)
}

/// The `<dd>` after `<dt>{label}</dt>`, or `None` when the line isn't there.
fn dd(page: &str, label: &str) -> Option<String> {
    let start = page.find(&format!("<dt>{label}</dt><dd>"))? + label.len() + 13;
    Some(page[start..start + page[start..].find("</dd>")?].to_string())
}

#[tokio::test]
async fn details_come_from_the_probe_first_then_mssp() {
    let (app, pool) = app_with_pool().await;
    let a = insert(&pool, "mud", "Mud", "telnet").await;
    let t = now();
    record_meta(
        &pool,
        a,
        t,
        &mssp(&[
            ("NAME", "Mud"),
            ("PLAYERS", "3"),
            ("LANGUAGE", "english"),
            ("CHARSET", "ASCII"),
            ("XTERM 256 COLORS", "1"),
            ("GMCP", "1"),
            ("MXP", "0"),
            ("MSDP", "1"),
            ("CREATED", "1994"),
            ("AREAS", "120"),
        ]),
    )
    .await
    .unwrap();
    // Our session saw GMCP, MCCP2 and MXP offered (plus low-level options).
    identity::record(
        &pool,
        a,
        Kind::TelnetOptions,
        "ECHO,GMCP,MCCP2,MSSP,MXP,NAWS,SGA,TTYPE",
        t,
    )
    .await
    .unwrap();
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert_eq!(dd(&page, "Language").as_deref(), Some("English"));
    assert_eq!(
        dd(&page, "Protocols").as_deref(),
        Some(
            "GMCP · <span class=\"rp\" title=\"reported by the server\">MSDP</span><span class=\"sr\"> (reported by the server)</span> · MCCP · MXP"
        ),
        "observed ones plain; MSDP only reported; MXP=0 overridden by what we saw"
    );
    assert!(
        dd(&page, "Colour").unwrap().contains(">256 colours<"),
        "reported by the server (no greeting)"
    );
    assert!(dd(&page, "Charset").unwrap().contains(">ASCII<"));
    assert_eq!(dd(&page, "Online since").as_deref(), Some("1994"));
    for hidden in ["NAWS", "TTYPE", "SGA", "ECHO", "AREAS", "120"] {
        assert!(
            !dd(&page, "Protocols").unwrap().contains(hidden)
                && !page.contains(&format!("<dt>{hidden}")),
            "{hidden}"
        );
    }

    // A server that reports nothing useful: no lines at all, and an implausible CREATED.
    let b = insert(&pool, "quiet", "Quiet", "telnet").await;
    record_meta(
        &pool,
        b,
        t,
        &mssp(&[("NAME", "Quiet"), ("CREATED", "1901")]),
    )
    .await
    .unwrap();
    let (_, page) = get(&app, "/a/quiet", &[]).await;
    for label in [
        "Language",
        "Charset",
        "Colour",
        "Protocols",
        "Online since",
        "Host key",
    ] {
        assert_eq!(dd(&page, label), None, "{label}");
    }
}

#[tokio::test]
async fn the_language_filter_and_english_names() {
    let (app, pool) = app_with_pool().await;
    let t = now();
    for (slug, name, lang) in [
        ("pku", "北大侠客行", "Chinese"),
        ("en", "English Mud", "English"),
        ("both", "Both", "English, German"),
    ] {
        let id = insert(&pool, slug, name, "telnet").await;
        record_meta(&pool, id, t, &mssp(&[("NAME", name), ("LANGUAGE", lang)]))
            .await
            .unwrap();
    }
    insert(&pool, "none", "No Language", "telnet").await;
    sqlx::query("UPDATE apps SET name_en = 'Peking University Xiake Xing' WHERE slug = 'pku'")
        .execute(&pool)
        .await
        .unwrap();
    let (_, page) = get(&app, "/", &[]).await;
    // The dropdown lists what live listings report, most first.
    let sel = &page[page.find("<select name=\"language\">").unwrap()..];
    let sel = &sel[..sel.find("</select>").unwrap()];
    assert_eq!(
        sel.matches("<option").count(),
        4,
        "Any, English, Chinese, German: {sel}"
    );
    assert!(sel.find(">English<").unwrap() < sel.find(">Chinese<").unwrap());
    let (_, page) = get(&app, "/?language=english", &[]).await;
    assert_eq!(visible(&page), ["both", "en"]);
    let (_, page) = get(&app, "/?language=German", &[]).await;
    assert_eq!(visible(&page), ["both"]);
    // A language nobody reports is ignored, like any unknown filter value.
    let (_, page) = get(&app, "/?language=klingon", &[]).await;
    assert_eq!(visible(&page).len(), 4);
    // The English name takes the tagline's place in the row, and is searchable.
    let row = &page[page.find("id=\"pku\"").unwrap()..];
    let row = &row[..row.find("</li>").unwrap()];
    assert!(row.contains("<span class=\"tg en\" lang=\"en\">Peking University Xiake Xing</span>"));
    assert!(!row.contains("A tagline"));
    let (_, page) = get(&app, "/?q=peking", &[]).await;
    assert_eq!(visible(&page), ["pku"]);
    // The app page: under the heading, and the tagline stays.
    let (_, page) = get(&app, "/a/pku", &[]).await;
    assert!(page.contains("<p class=\"name-en\" lang=\"en\">Peking University Xiake Xing</p>"));
    assert!(page.contains("<p class=\"tagline\">A tagline</p>"));
}

#[tokio::test]
async fn editorial_descriptions_never_replace_an_owners() {
    let (app, pool) = app_with_pool().await;
    insert(&pool, "seeded", "Seeded", "telnet").await;
    let owned = insert(&pool, "owned", "Owned", "telnet").await;
    sqlx::query(
        "UPDATE apps SET description = 'Written by the owner.', description_source = 'owner' WHERE id = ?",
    )
    .bind(owned)
    .execute(&pool)
    .await
    .unwrap();
    let csv = "slug,name_en,description,sources\n\
        seeded,Seeded EN,A MUD running since 1998.,https://example.org/history https://example.org/b\n\
        owned,,An editorial text.,https://example.org/c\n\
        nobody,,Text.,https://example.org/d\n\
        seeded,,No source.,\n";
    let dry = ttyd::editorial::run(&pool, csv.as_bytes(), true, now())
        .await
        .unwrap();
    assert_eq!((dry.described, dry.named), (1, 1));
    let (d, s): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT description, description_source FROM apps WHERE slug = 'seeded'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((d, s), (None, None), "a dry run writes nothing");

    let r = ttyd::editorial::run(&pool, csv.as_bytes(), false, now())
        .await
        .unwrap();
    assert_eq!((r.described, r.named), (1, 1), "{}", r.render());
    assert_eq!(r.kept_owner, ["owned"]);
    assert_eq!(r.unknown, ["nobody"]);
    assert_eq!(r.invalid.len(), 1, "a description without a source");
    let row: (String, String, String, String) = sqlx::query_as(
        "SELECT description, description_source, description_refs, name_en FROM apps WHERE slug = 'seeded'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        row,
        (
            "A MUD running since 1998.".into(),
            "editorial".into(),
            "https://example.org/history\nhttps://example.org/b".into(),
            "Seeded EN".into()
        )
    );
    let owner: String = sqlx::query_scalar("SELECT description FROM apps WHERE id = ?")
        .bind(owned)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(owner, "Written by the owner.");
    // Logged without a user.
    let logged: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM listing_changes WHERE field = 'description' AND user_id IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(logged, 1);
    // Public: the description, never its sources.
    let (_, page) = get(&app, "/a/seeded", &[]).await;
    assert!(page.contains("A MUD running since 1998."));
    assert!(!page.contains("example.org/history"));
    let (_, json) = get(&app, "/listings.json", &[]).await;
    assert!(!json.contains("example.org/history") && json.contains("Seeded EN"));
    // Running it again changes nothing.
    let again = ttyd::editorial::run(&pool, csv.as_bytes(), false, now())
        .await
        .unwrap();
    assert_eq!((again.described, again.named), (0, 0));

    // An owner's edit through the form makes the description theirs: the import keeps off.
    let a = ttyd::db::apps::get_by_slug(&pool, "seeded")
        .await
        .unwrap()
        .unwrap();
    let input = ttyd::domain::validate::AppInput {
        name: "Seeded".into(),
        kind: "mud".into(),
        protocol: "telnet".into(),
        host: "seeded.example".into(),
        port: "4000".into(),
        access: "open".into(),
        multi_user: "yes".into(),
        description: "My own words.".into(),
        ..Default::default()
    };
    let valid = ttyd::domain::validate::validate(&input).unwrap();
    let mut tx = ttyd::db::begin_write(&pool).await.unwrap();
    ttyd::db::apps::update_fields(&mut tx, a.id, &valid, false, None, now())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let r = ttyd::editorial::run(&pool, csv.as_bytes(), false, now())
        .await
        .unwrap();
    assert_eq!(r.kept_owner, ["seeded", "owned"]);
    let (d, s, refs): (String, String, Option<String>) = sqlx::query_as(
        "SELECT description, description_source, description_refs FROM apps WHERE slug = 'seeded'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (d.as_str(), s.as_str(), refs),
        ("My own words.", "owner", None)
    );
}
