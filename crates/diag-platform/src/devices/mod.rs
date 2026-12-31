//! Read-only PnP inventory, native interface notifications and explicit device dialogs.
mod guidance;
mod inventory;
mod properties;
mod watcher;
pub use guidance::{ProblemGuidance, lookup_cm_problem_guidance};
pub(crate) use inventory::properties::{driver_date, dword, is_present, string};
pub use inventory::{enumerate_devices_and_drivers, parse_usb_device_detail};
pub use properties::valid_device_instance_id;
pub use properties::{device_properties_arguments, open_device_properties_dialog};
pub use watcher::DeviceChangeWatcher;
