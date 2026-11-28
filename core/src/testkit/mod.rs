//! Test support, not engine API.
//!
//! - [`Fixture`] (feature `testkit`, and in tests): temporary directory trees
//!   for tests.
//! - [`generated_index`] (feature `testkit`, and in tests): a large
//!   in-memory index for timings.
//! - [`VirtualTree`] (feature `testkit`, and in tests): a small in-memory
//!   tree at real-looking paths (`/Users/me`, `/Library`), classified.
//! - [`generate_tree`] (feature `bench-tree`, which `testkit` includes): the
//!   generated tree `grain bench` measures. The release CLI enables only this
//!   feature, so no test hooks are compiled into it.

#[cfg(any(test, feature = "testkit"))]
mod fixture;
#[cfg(any(test, feature = "testkit"))]
mod index;
mod tree;
#[cfg(any(test, feature = "testkit"))]
mod virtual_tree;

#[cfg(any(test, feature = "testkit"))]
pub use fixture::Fixture;
#[cfg(any(test, feature = "testkit"))]
pub use index::{generated_index, generated_index_at};
pub use tree::generate_tree;
#[cfg(any(test, feature = "testkit"))]
pub use virtual_tree::{VirtualTree, VIRTUAL_HOME};
