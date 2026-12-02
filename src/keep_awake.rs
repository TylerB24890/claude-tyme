use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

const REASON: &str = "Claude is working";

/// Keeps the Mac from going to sleep while Claude works. The display can still sleep, and closing the lid still sleeps the Mac.
#[derive(Default)]
pub struct KeepAwake {
    activity: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

impl KeepAwake {
    pub fn set(&mut self, working: bool) {
        let info = NSProcessInfo::processInfo();
        match (working, self.activity.take()) {
            (true, None) => {
                let reason = NSString::from_str(REASON);
                self.activity = Some(
                    info.beginActivityWithOptions_reason(NSActivityOptions::UserInitiated, &reason),
                );
            }
            (false, Some(activity)) => unsafe { info.endActivity(&activity) },
            (_, held) => self.activity = held,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn asserted() -> bool {
        let output = Command::new("pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        let ours = format!("pid {}(", std::process::id());
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.trim_start().starts_with(&ours) && line.contains(REASON))
    }

    #[test]
    fn the_mac_is_kept_awake_only_while_working() {
        let mut awake = KeepAwake::default();
        awake.set(true);
        assert!(asserted());
        awake.set(false);
        assert!(!asserted());
    }
}
