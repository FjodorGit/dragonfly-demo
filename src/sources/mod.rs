//! Adapters for everything outside: entry points now; feed, EDGAR and web adapters later.
//! Fetches and parses only; never judges trust.

pub mod bluesky;
pub mod edgar;
pub mod edgar_fts;
pub mod entry;
pub mod gdelt;
pub mod google_news;
pub mod google_resolve;
pub mod hacker_news;
pub mod http;
pub mod insiders;
pub mod peers;
pub mod ten_k;
pub mod web;
pub mod wikidata;
