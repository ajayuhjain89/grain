//! Test support, not engine API.
//!
//! - [`Fixture`] (feature `testkit`, and in tests): temporary directory trees
//!   for tests.
//! - [`generate_tree`] (feature `bench-tree`, which `testkit` includes): the
//!   generated tree `grain bench` measures. The release CLI enables only this
//!   feature, so no test hooks are compiled into it.

#[cfg(any(test, feature = "testkit"))]
mod fixture;
mod tree;

#[cfg(any(test, feature = "testkit"))]
pub use fixture::Fixture;
pub use tree::generate_tree;
