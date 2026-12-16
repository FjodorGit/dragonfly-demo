//! Model client, prompts and tasks. Tasks never touch SQL; callers store what they return.

pub mod extract_profile;
pub mod openai;
pub mod resolve_people;
pub mod select_entities;
