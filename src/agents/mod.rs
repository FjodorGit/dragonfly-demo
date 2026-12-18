//! Model client, prompts and tasks. Tasks never touch SQL; callers store what they return.

pub mod analyst;
pub mod classify_sources;
pub mod compare_figures;
pub mod extract_claims;
pub mod extract_profile;
pub mod group_claims;
pub mod link_claims;
pub mod openai;
pub mod pick_headline;
pub mod propose_questions;
pub mod resolve_people;
pub mod review_answer;
pub mod screen_leads;
pub mod select_entities;
pub mod split_questions;
pub mod write_overview;
