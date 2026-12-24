//! The coding engine CollabCore ships (our fork of T3 Code): found in the bundle, started on its own port with its
//! own data folder, signed in without a click, and reused by the next launch.

#[derive(Clone, Debug, PartialEq)]
pub enum EngineState {
    Starting,
    Ready,
    Failed(String),
}
