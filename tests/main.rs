//! All integration tests, as one test binary (one link instead of one per file, which
//! keeps build output small). Each file is a module; tests show as `<file>::<test>`.
//! `autotests = false` in Cargo.toml stops Cargo building the files separately as well.

mod common;

mod app_pages;
mod badges;
mod categories;
mod client_parity;
mod details;
mod findability;
mod greetings;
mod history;
mod identity;
mod import;
mod log_lint;
mod migrations;
mod net_guard_lint;
mod probe_db;
mod scope;
mod startup;
mod static_players;
mod template_lint;
mod terminal;
mod text_files;
mod uptime;
mod usage;
mod web;
mod write_lint;
