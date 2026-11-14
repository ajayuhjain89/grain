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
    glob_specificity, EvidenceKind, LoadError, Matcher, Rule, RuleAction, RuleSafety, RuleSet,
    SmartGroup, Toolchain,
};

/// The built-in packs as `(file name, TOML)`, in load order.
///
/// The order matters where two rules score the same specificity (ties go to
/// the rule loaded first): every specific pack comes before `caches.toml`,
/// whose `~/Library/Caches/*` ties with `~/Library/Caches/*.ShipIt`
/// (`updaters.toml`), and `dev-tools.toml` (whose `~/.cache/*` is the broad
/// rule there) comes after the AI model and package manager packs.
/// `tests/rule_packs.rs` pins both. `smart.toml` holds the smart
/// suggestion groups (stage 3b), which replace the age-only installer and
/// download video rules.
pub fn builtin() -> &'static [(&'static str, &'static str)] {
    macro_rules! pack {
        ($name:literal) => {
            ($name, include_str!(concat!("../../../rules/", $name)))
        };
    }
    &[
        pack!("xcode.toml"),
        pack!("projects.toml"),
        pack!("package-managers.toml"),
        pack!("leftovers.toml"),
        pack!("ios.toml"),
        pack!("app-extras.toml"),
        pack!("ai-models.toml"),
        pack!("virtual-machines.toml"),
        pack!("updaters.toml"),
        pack!("apps.toml"),
        pack!("docker.toml"),
        pack!("simulators.toml"),
        pack!("dev-tools.toml"),
        pack!("caches.toml"),
        // Smart groups match nothing in rule evaluation; last, so they
        // never decide a tie.
        pack!("smart.toml"),
    ]
}
