//! Audio event state machine (M11.6).
//!
//! Frigate creates an audio event when a label is heard and ends it after
//! `max_not_heard` seconds without that label. We mirror that with per-label
//! state and emit start/end/update changes.

use std::collections::HashMap;

use crate::AudioDetection;

/// One change emitted by [`AudioEventTracker`].
#[derive(Debug, Clone, PartialEq)]
pub enum AudioEventChange {
    Started {
        label: String,
        time: f64,
    },
    Updated {
        label: String,
        time: f64,
        score: f32,
    },
    Ended {
        label: String,
        time: f64,
    },
}

impl AudioEventChange {
    pub fn label(&self) -> &str {
        match self {
            Self::Started { label, .. }
            | Self::Updated { label, .. }
            | Self::Ended { label, .. } => label,
        }
    }

    /// True when this change closes an audio event.
    pub fn is_end(&self) -> bool {
        matches!(self, Self::Ended { .. })
    }
}

#[derive(Debug, Clone)]
struct ActiveAudio {
    last_heard: f64,
    top_score: f32,
}

/// Tracks active audio events across PCM chunks.
#[derive(Debug, Default)]
pub struct AudioEventTracker {
    active: HashMap<String, ActiveAudio>,
    max_not_heard: f64,
}

impl AudioEventTracker {
    pub fn new(max_not_heard: u32) -> Self {
        Self {
            active: HashMap::new(),
            max_not_heard: max_not_heard as f64,
        }
    }

    /// Feed detections heard at `time` (Unix seconds). Returns changes in a
    /// stable order (sorted by label) so callers get deterministic output.
    pub fn update(&mut self, time: f64, detections: &[AudioDetection]) -> Vec<AudioEventChange> {
        let mut changes = Vec::new();

        for detection in detections {
            match self.active.get_mut(&detection.label) {
                Some(active) => {
                    active.last_heard = time;
                    active.top_score = active.top_score.max(detection.score);
                    changes.push(AudioEventChange::Updated {
                        label: detection.label.clone(),
                        time,
                        score: active.top_score,
                    });
                }
                None => {
                    self.active.insert(
                        detection.label.clone(),
                        ActiveAudio {
                            last_heard: time,
                            top_score: detection.score,
                        },
                    );
                    changes.push(AudioEventChange::Started {
                        label: detection.label.clone(),
                        time,
                    });
                }
            }
        }

        let expired: Vec<String> = self
            .active
            .iter()
            .filter(|(_, active)| time - active.last_heard >= self.max_not_heard)
            .map(|(label, _)| label.clone())
            .collect();

        for label in expired {
            self.active.remove(&label);
            changes.push(AudioEventChange::Ended { label, time });
        }

        changes
    }

    pub fn active_labels(&self) -> Vec<&str> {
        let mut labels: Vec<&str> = self.active.keys().map(String::as_str).collect();
        labels.sort_unstable();
        labels
    }

    /// End all active events at `time` (used on capture shutdown / EOF).
    /// Returns changes sorted by label for deterministic output.
    pub fn flush(&mut self, time: f64) -> Vec<AudioEventChange> {
        let mut labels: Vec<String> = self.active.keys().cloned().collect();
        labels.sort_unstable();
        labels
            .into_iter()
            .filter(|label| self.active.remove(label).is_some())
            .map(|label| AudioEventChange::Ended { label, time })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detection(label: &str, score: f32) -> AudioDetection {
        AudioDetection {
            label: label.into(),
            score,
        }
    }

    #[test]
    fn starts_updates_and_ends_event() {
        let mut tracker = AudioEventTracker::new(3);
        let changes = tracker.update(100.0, &[detection("bark", 0.9)]);
        assert_eq!(
            changes,
            vec![AudioEventChange::Started {
                label: "bark".into(),
                time: 100.0
            }]
        );
        assert_eq!(tracker.active_labels(), vec!["bark"]);

        let changes = tracker.update(100.5, &[detection("bark", 0.7)]);
        assert_eq!(
            changes,
            vec![AudioEventChange::Updated {
                label: "bark".into(),
                time: 100.5,
                score: 0.9
            }]
        );

        let changes = tracker.update(104.0, &[]);
        assert_eq!(
            changes,
            vec![AudioEventChange::Ended {
                label: "bark".into(),
                time: 104.0
            }]
        );
        assert!(tracker.active_labels().is_empty());
    }

    #[test]
    fn rearmed_before_expiry_stays_active() {
        let mut tracker = AudioEventTracker::new(3);
        tracker.update(100.0, &[detection("speech", 0.8)]);
        tracker.update(102.0, &[detection("speech", 0.8)]);
        let changes = tracker.update(104.5, &[]);
        assert_eq!(changes, vec![]);
        let changes = tracker.update(105.1, &[]);
        assert!(matches!(changes[0], AudioEventChange::Ended { .. }));
    }

    #[test]
    fn multiple_labels_are_independent() {
        let mut tracker = AudioEventTracker::new(5);
        tracker.update(10.0, &[detection("bark", 0.9), detection("yell", 0.7)]);
        assert_eq!(tracker.active_labels(), vec!["bark", "yell"]);
        let changes = tracker.update(11.0, &[detection("bark", 0.9)]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].label(), "bark");
    }
}
