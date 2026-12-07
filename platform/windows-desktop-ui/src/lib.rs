#![deny(unsafe_code)]

//! Narrow Windows presentation adapter. No process, network, key or enrollment authority.

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;

/// Keep an interactive launch error visible until the user dismisses it.
///
/// Callers must render the same diagnosis to stderr first. A redirected file/pipe is a deliberate
/// CLI/test capture destination; it must never be blocked by a modal desktop window.
pub fn show_error_unless_redirected(
    title: &'static str,
    code: &'static str,
    message: &'static str,
) -> bool {
    #[cfg(windows)]
    {
        windows::show_error_unless_redirected(title, &format!("{message}\n\nCode: {code}"))
    }
    #[cfg(not(windows))]
    {
        let _ = (title, code, message);
        false
    }
}

/// Copy a bounded, already redacted native report. This never reads the clipboard.
pub fn copy_redacted_report(report: &str) -> bool {
    if report.is_empty() || report.len() > 20_480 || report.contains('\0') {
        return false;
    }
    #[cfg(windows)]
    {
        windows::copy_redacted_report(report)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Inform the user after a successful native report copy.
pub fn show_report_copied() {
    #[cfg(windows)]
    {
        windows::show_report_copied();
    }
}

/// Display the status the caller observed. Only an interactive, default-No
/// Retry prompt can return consent for a new attempt.
pub fn show_profile_save_status(message: &'static str, offer_retry: bool) -> bool {
    #[cfg(windows)]
    {
        windows::show_profile_save_status(message, offer_retry)
    }
    #[cfg(not(windows))]
    {
        let _ = (message, offer_retry);
        false
    }
}

/// A URI can be invoked outside the CRM origin. An explicit, default-NO
/// native decision is required before discarding a READY local working copy.
/// Headless/non-Windows callers are never allowed to imply consent.
pub fn confirm_ready_local_copy_removal() -> bool {
    #[cfg(windows)]
    {
        windows::confirm_ready_local_copy_removal()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(any(windows, test))]
fn redirected_file_type(file_type: u32) -> bool {
    // FILE_TYPE_REMOTE is an obsolete modifier, not a distinct destination type.
    matches!(file_type & !0x8000, 1 | 3)
}

#[cfg(test)]
mod tests {
    use super::redirected_file_type;

    #[test]
    fn captured_errors_never_require_an_interactive_desktop() {
        assert!(redirected_file_type(1)); // FILE_TYPE_DISK
        assert!(redirected_file_type(3)); // FILE_TYPE_PIPE
        assert!(redirected_file_type(0x8003));
        assert!(!redirected_file_type(2)); // FILE_TYPE_CHAR / console
        assert!(!redirected_file_type(0)); // no attached console
    }
}
