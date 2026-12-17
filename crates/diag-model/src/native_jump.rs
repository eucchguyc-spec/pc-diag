//! A native location is inert until the user explicitly requests a jump.
//! No command lines or application names are deserialized from snapshots.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeJumpTarget {
    EventRecord {
        channel: String,
        record_id: u64,
        #[serde(default = "default_radius")]
        context_radius: u64,
    },
    EventChannel {
        channel: String,
    },
    FileInExplorer {
        path: String,
    },
    DeviceProperties {
        instance_id: String,
    },
    ServicesConsole,
}

const fn default_radius() -> u64 {
    NativeJumpTarget::DEFAULT_CONTEXT_RADIUS
}

impl NativeJumpTarget {
    pub const DEFAULT_CONTEXT_RADIUS: u64 = 5;

    pub fn event_record(channel: impl Into<String>, record_id: u64) -> Self {
        Self::EventRecord {
            channel: channel.into(),
            record_id,
            context_radius: Self::DEFAULT_CONTEXT_RADIUS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contextual_default_and_explicit_exact_are_distinct() {
        let value = serde_json::json!({"EventRecord":{"channel":"System","record_id":41}});
        let target: NativeJumpTarget = serde_json::from_value(value).unwrap();
        assert_eq!(target, NativeJumpTarget::event_record("System", 41));
        let mut json = serde_json::to_value(target).unwrap();
        assert_eq!(json["EventRecord"]["context_radius"], 5);
        json["EventRecord"]["context_radius"] = 0.into();
        assert!(matches!(
            serde_json::from_value::<NativeJumpTarget>(json),
            Ok(NativeJumpTarget::EventRecord {
                context_radius: 0,
                ..
            })
        ));
    }
}
