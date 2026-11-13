//! Rule packs: what Grain suggests cleaning, and why (spec §3.1).
//!
//! Built-in packs are embedded from `rules/*.toml` at build time; user packs
//! come from `<support dir>/rules/*.toml`. [`load`] parses them and checks
//! each rule; a rule or file that fails a check is skipped and reported in
//! [`RuleSet::errors`], and built-in rules always win over user rules with the
//! same id. The checks make "age never makes anything safe" a load error: a
//! `safe` rule must come back automatically and may not use `older_than_days`
//! or `unused_days`.

mod load;
mod model;

pub use load::load;
pub use model::{
    EvidenceKind, LoadError, Matcher, Rule, RuleAction, RuleSafety, RuleSet, Toolchain,
};

/// The built-in packs as `(file name, TOML)`.
pub fn builtin() -> &'static [(&'static str, &'static str)] {
    &[]
}
