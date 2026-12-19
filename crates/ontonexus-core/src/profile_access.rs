//! Object-level checks for virtual profile fixtures. No bearer token, data
//! access or grant issuance. The caller must load current state under lock,
//! perform the ordinary KB check, and check again at each use boundary.
use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Action {
    Read,
    Execute,
    Review,
    Publish,
    History,
    Export,
}

/// The subject is a local pseudonymous object, independent of the actor.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Scope<'a> {
    pub kb: Uuid,
    pub subject: Uuid,
    pub actor: Uuid,
    pub purpose: &'a str,
    pub action: Action,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Binding<'a> {
    pub scope: Scope<'a>,
    pub profile_version: Uuid,
    pub grant_version: Uuid,
}

/// Trusted server state only. Never deserialize this from request data.
#[derive(Clone, Copy)]
pub struct Grant<'a> {
    pub binding: Binding<'a>,
    pub valid_from: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub revoked: bool,
}

pub struct Current<'a> {
    pub kb: Uuid,
    pub subject: Uuid,
    pub profile_version: Uuid,
    pub actor: Uuid,
    pub kb_access: bool,
    pub account_active: bool,
    pub grant: Option<Grant<'a>>,
}

/// The operation is fixed by the server, not the stored job or client.
/// A single denial result avoids disclosing whether a subject exists.
pub fn permits(
    current: &Current<'_>,
    request: Binding<'_>,
    operation: Action,
    now: DateTime<Utc>,
) -> bool {
    let Some(grant) = current.grant else {
        return false;
    };
    let scope = request.scope;
    current.kb_access
        && current.account_active
        && !grant.revoked
        && grant.valid_from <= now
        && now < grant.expires_at
        && ![
            scope.kb,
            scope.subject,
            scope.actor,
            request.profile_version,
            request.grant_version,
        ]
        .iter()
        .any(Uuid::is_nil)
        && !scope.purpose.is_empty()
        && scope.purpose.trim() == scope.purpose
        && scope.purpose.chars().count() <= 128
        && !scope.purpose.chars().any(char::is_control)
        && current.kb == scope.kb
        && current.subject == scope.subject
        && current.actor == scope.actor
        && current.profile_version == request.profile_version
        && operation == scope.action
        && grant.binding == request
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn fixture() -> (Current<'static>, Binding<'static>, DateTime<Utc>) {
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let scope = Scope {
            kb: Uuid::from_u128(1),
            actor: Uuid::from_u128(2),
            subject: Uuid::from_u128(3),
            purpose: "virtual-review",
            action: Action::Execute,
        };
        let binding = Binding {
            scope,
            profile_version: Uuid::from_u128(4),
            grant_version: Uuid::from_u128(5),
        };
        let grant = Grant {
            binding,
            valid_from: now,
            expires_at: now + Duration::minutes(10),
            revoked: false,
        };
        (
            Current {
                kb: scope.kb,
                actor: scope.actor,
                subject: scope.subject,
                profile_version: binding.profile_version,
                account_active: true,
                kb_access: true,
                grant: Some(grant),
            },
            binding,
            now,
        )
    }

    #[test]
    fn membership_alone_never_grants_profile_access() {
        let (mut state, job, now) = fixture();
        assert!(permits(&state, job, Action::Execute, now));
        state.grant = None;
        assert!(!permits(&state, job, Action::Execute, now));
    }

    #[test]
    fn exact_member_subject_kb_purpose_and_operation() {
        let (state, job, now) = fixture();
        for scope in [
            Scope {
                actor: Uuid::from_u128(11),
                ..job.scope
            },
            Scope {
                kb: Uuid::from_u128(12),
                ..job.scope
            },
            Scope {
                subject: Uuid::from_u128(13),
                ..job.scope
            },
            Scope {
                purpose: "virtual",
                ..job.scope
            },
        ] {
            assert!(!permits(
                &state,
                Binding { scope, ..job },
                Action::Execute,
                now
            ));
        }
        for op in [
            Action::Read,
            Action::Review,
            Action::Publish,
            Action::History,
            Action::Export,
        ] {
            assert!(!permits(&state, job, op, now));
        }
    }

    #[test]
    fn recheck_before_write_and_after_regrant_rejects_an_old_job() {
        let (mut state, job, now) = fixture();
        assert!(permits(&state, job, Action::Execute, now));
        state.grant.as_mut().unwrap().revoked = true;
        assert!(!permits(&state, job, Action::Execute, now));
        let replacement = Binding {
            grant_version: Uuid::from_u128(6),
            ..job
        };
        state.grant = Some(Grant {
            binding: replacement,
            revoked: false,
            ..state.grant.unwrap()
        });
        assert!(!permits(&state, job, Action::Execute, now));
        assert!(permits(&state, replacement, Action::Execute, now));
        state.profile_version = Uuid::from_u128(7);
        assert!(!permits(&state, replacement, Action::Execute, now));
    }

    #[test]
    fn current_identity_access_and_clock_are_independent_of_job_claims() {
        let (mut state, job, now) = fixture();
        assert!(!permits(
            &state,
            job,
            Action::Execute,
            now - Duration::seconds(1)
        ));
        assert!(!permits(
            &state,
            job,
            Action::Execute,
            now + Duration::minutes(10)
        ));
        state.account_active = false;
        assert!(!permits(&state, job, Action::Execute, now));
        state.account_active = true;
        state.kb_access = false;
        assert!(!permits(&state, job, Action::Execute, now));
        state.kb_access = true;
        state.actor = Uuid::from_u128(8);
        assert!(!permits(&state, job, Action::Execute, now));
    }
}
