//! Spring physics and demand-driven companion state machine.

mod machine;
mod spring;

pub use machine::{
    AbsorbHandoff, CompanionMachine, DEFAULT_DETACH_DISTANCE_PT, NOTCH_PULL_DEADZONE_PT,
    NotchGeometry, NotchHostMachine, NotchHostMode, NotchHostSnapshot, PerchUiState, PinchOffSpawn,
    Point2, Rect2, StageMode, StageSnapshot, compute_screen_gaze,
};
pub use spring::{MAX_DT_SECS, Spring1D, Spring2D, SpringParams};
