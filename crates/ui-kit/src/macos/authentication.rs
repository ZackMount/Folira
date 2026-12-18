//! One native device-owner challenge. Each request owns its reply channel and context.
use block2::RcBlock;
use objc2::{rc::Retained, runtime::Bool};
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAError, LAErrorDomain, LAPolicy};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Approved,
    Cancelled,
    Failed,
    Unavailable,
}

#[must_use]
pub struct Prompt {
    context: Retained<LAContext>,
    result: Receiver<Outcome>,
}

fn outcome(success: bool, error: Option<&NSError>) -> Outcome {
    if success && error.is_none() {
        return Outcome::Approved;
    }
    let Some(error) = error else {
        return Outcome::Failed;
    };
    // SAFETY: LocalAuthentication exports a process-lifetime NSString constant.
    if *error.domain() != *unsafe { LAErrorDomain } {
        return Outcome::Failed;
    }
    match LAError(error.code()) {
        LAError::UserCancel | LAError::SystemCancel | LAError::AppCancel => Outcome::Cancelled,
        LAError::AuthenticationFailed => Outcome::Failed,
        _ => Outcome::Unavailable,
    }
}

impl Prompt {
    /// # Errors
    /// Returns an error if the system cannot verify the current user.
    pub fn begin(reason: &str, wake: impl Fn() + Send + Sync + 'static) -> Result<Self, Outcome> {
        // An empty localizedReason raises NSInvalidArgumentException.
        if reason.trim().is_empty() {
            return Err(Outcome::Unavailable);
        }
        let policy = LAPolicy::DeviceOwnerAuthentication;
        // SAFETY: A fresh, owned LAContext is confined to this request. This
        // preflight runs on the caller's thread, never in a framework reply.
        let context = unsafe {
            let context = LAContext::new();
            context
                .canEvaluatePolicy_error(policy)
                .map_err(|e| outcome(false, Some(&e)))?;
            context
        };
        let (send, result) = mpsc::channel();
        let reply = RcBlock::new(move |success: Bool, error: *mut NSError| {
            // SAFETY: The optional NSError belongs to the framework and is
            // valid for the duration of this callback. Only the enum escapes.
            let decision = outcome(success.as_bool(), unsafe { error.as_ref() });
            if send.send(decision).is_ok() {
                wake();
            }
        });
        let reason = NSString::from_str(reason);
        // SAFETY: The system copies the escaping block. Its captures are
        // Send + Sync and the reason is a nonempty NSString. The owner policy
        // already includes password fallback, so no second evaluation is needed.
        unsafe { context.evaluatePolicy_localizedReason_reply(policy, &reason, &reply) };
        Ok(Self { context, result })
    }

    #[must_use]
    pub fn poll(&self) -> Option<Outcome> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Outcome::Unavailable),
        }
    }
}

impl Drop for Prompt {
    fn drop(&mut self) {
        // SAFETY: The owned context is live. Invalidation cancels outstanding
        // evaluation and is safe after a completed evaluation, too.
        unsafe { self.context.invalidate() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_errors_never_approve_an_operation() {
        assert_eq!(outcome(true, None), Outcome::Approved);
        assert_eq!(outcome(false, None), Outcome::Failed);
        for (code, expected) in [
            (LAError::UserCancel, Outcome::Cancelled),
            (LAError::SystemCancel, Outcome::Cancelled),
            (LAError::AppCancel, Outcome::Cancelled),
            (LAError::AuthenticationFailed, Outcome::Failed),
            (LAError::PasscodeNotSet, Outcome::Unavailable),
            (LAError::InvalidContext, Outcome::Unavailable),
        ] {
            // SAFETY: The framework owns its domain constant and nil userInfo
            // is valid for every NSError in this test.
            let error =
                unsafe { NSError::errorWithDomain_code_userInfo(LAErrorDomain, code.0, None) };
            assert_eq!(outcome(false, Some(&error)), expected);
            assert_ne!(outcome(true, Some(&error)), Outcome::Approved);
        }
        assert!(matches!(
            Prompt::begin("  ", || unreachable!()),
            Err(Outcome::Unavailable)
        ));
    }
}
