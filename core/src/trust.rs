//! Core holds the permission to control the Mac, so it only works for the OpenDive app: any other
//! program that starts it is refused.

use security_framework::os::macos::code_signing::{Flags, GuestAttributes, SecCode, SecRequirement};

pub fn parent_satisfies(requirement: &str) -> Result<(), String> {
    let refuse = |_| "OpenDive Core only works inside the OpenDive app".to_string();
    let req: SecRequirement = requirement.parse().map_err(refuse)?;
    let mut a = GuestAttributes::new();
    a.set_pid(unsafe { libc::getppid() });
    let parent = SecCode::copy_guest_with_attribues(None, &a, Flags::NONE).map_err(refuse)?;
    parent.check_validity(Flags::NONE, &req).map_err(refuse)
}

#[cfg(test)]
mod tests {
    #[test]
    fn strangers_are_refused() {
        // The test runner is not OpenDive.
        assert!(super::parent_satisfies("identifier \"app.opendive.OpenDive\" and anchor apple generic").is_err());
        assert!(super::parent_satisfies("not a requirement").is_err());
    }
}
