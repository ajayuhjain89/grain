#![deny(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod accounting;
pub mod actions;
pub mod activity;
pub mod classify;
pub mod dupes;
pub mod error;
pub mod explain;
pub mod health;
pub mod history;
pub mod index;
pub mod junk;
pub mod layout;
pub mod lens;
pub mod live;
pub mod overrides;
pub mod qos;
pub mod relevance;
pub mod rules;
pub mod safety;
pub mod scan;
pub mod search;
pub mod store;
pub mod suggest;
#[cfg(any(test, feature = "testkit", feature = "bench-tree"))]
pub mod testkit;
pub mod totals;
pub mod units;
pub mod usage;

pub use error::{GrainError, Result};
