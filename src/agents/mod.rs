//! Model client, prompts and tasks. Tasks never touch SQL; callers store what they return.

pub mod analyst;
pub mod extract_claims;
pub mod extract_profile;
pub mod openai;
pub mod pick_headline;
pub mod propose_questions;
pub mod resolve_people;
pub mod screen_leads;
pub mod select_entities;
