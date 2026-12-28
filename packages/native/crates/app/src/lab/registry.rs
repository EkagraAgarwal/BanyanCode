//! Every optional feature, one line each. Merged by union, so features land in any order.

use super::Feature;

#[rustfmt::skip]
pub const FEATURES: &[Feature] = &[
    super::away::FEATURE,
    super::board::FEATURE,
    super::claims::FEATURE,
    super::drift::FEATURE,
    super::fuel::FEATURE,
    super::lessons::FEATURE,
    super::playbooks::FEATURE,
    super::pulse::FEATURE,
    super::radar::FEATURE,
    super::rollcall::FEATURE,
    super::scores::FEATURE,
    super::tripwires::FEATURE,
    super::wires::FEATURE,
];
