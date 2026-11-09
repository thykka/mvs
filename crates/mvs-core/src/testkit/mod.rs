//! Reusable harnesses for the guardrail tests that the specs require before
//! their features exist (docs/dev/GUARDRAILS.md). Each feature's Tier 1 test
//! plugs its real types into one of these.
//!
//! - [`undo`]: #7 undo round-trip
//! - [`roundtrip`]: #8 project file round-trip
//! - [`fixtures`]: #15 old-version project fixtures
//! - [`seek`]: #16 seek equivalence
//!
//! Every `check_*` function returns `Err` with a readable report instead of
//! panicking, so the harnesses can test that they catch bugs.

pub mod fixtures;
pub mod roundtrip;
pub mod seek;
pub mod undo;
