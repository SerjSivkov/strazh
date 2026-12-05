//! Object tracking for the NVR pipeline.
//!
//! M5.1: IOU matching with a constant-velocity prediction, coasting for
//! missed detections, stationary counting and a short position history.
//! Zones, events, snapshots and MQTT build on top of [`TrackedObject`].

pub mod tracker;

pub use tracker::{TrackConfig, TrackedObject, Tracker};
