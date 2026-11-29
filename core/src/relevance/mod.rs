//! Smart suggestions (stage 3b): how this person uses their own files.
//!
//! Swift collects signals (Spotlight usage, metadata, content checks) and
//! hands them over; this module keeps them ([`features`]) and decides from
//! them. Nothing here stores extracted text: features are dates, counts,
//! flags and categories only (spec §6.1, §6.6).

pub mod baseline;
pub mod features;
pub mod floor;
pub mod ids;
pub mod kind;
pub mod learn;
#[cfg(test)]
mod noise;
pub mod sensitive;
pub mod smart;
#[cfg(test)]
pub(crate) mod synthetic;
