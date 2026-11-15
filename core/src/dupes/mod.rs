//! Duplicate finding (spec §A1, §A2, §A4): which files are looked at,
//! hashing and the hash cache, duplicate folders and similar projects,
//! which copy is kept and the checks before acting (spec §A3, §A5).

pub mod cache;
pub mod find;
pub mod folders;
pub mod hash;
pub mod keep;
pub mod plan;
pub mod projects;
pub mod scope;
