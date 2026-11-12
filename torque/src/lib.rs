//! Library target: the same modules the `torque` binary uses, exposed so the
//! parity tests can check the tuning table against the reference.

pub mod daemon;
pub mod doctor;
pub mod game;
pub mod namespace;
pub mod paths;
pub mod profiles;
pub mod pulse;
pub mod sandbox;
pub mod session;
pub mod setup;
pub mod steam;
pub mod tuning;
pub mod wheels;
