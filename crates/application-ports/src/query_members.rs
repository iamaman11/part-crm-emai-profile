use crate::query::{QueryPage, QueryPageRequest, QueryPortError};
use core::future::Future;
use identity_access_domain::{MembershipRole, MembershipStatus};
use profile_platform_primitives::{ActorContext, ActorId, AggregateVersion};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemberReadProjection {
    actor_id: ActorId,
    role: MembershipRole,
    status: MembershipStatus,
    version: Option<AggregateVersion>,
}

impl MemberReadProjection {
    #[must_use]
    pub const fn new(actor_id: ActorId, role: MembershipRole, status: MembershipStatus) -> Self {
        Self {
            actor_id,
            role,
            status,
            version: None,
        }
    }

    #[must_use]
    pub const fn with_version(mut self, version: AggregateVersion) -> Self {
        self.version = Some(version);
        self
    }

    #[must_use]
    pub const fn version(&self) -> Option<AggregateVersion> {
        self.version
    }

    #[must_use]
    pub const fn actor_id(&self) -> &ActorId {
        &self.actor_id
    }

    #[must_use]
    pub const fn role(&self) -> MembershipRole {
        self.role
    }

    #[must_use]
    pub const fn status(&self) -> MembershipStatus {
        self.status
    }
}

pub trait MemberReadModelPort {
    fn list_members(
        &self,
        actor: &ActorContext,
        page: &QueryPageRequest,
    ) -> impl Future<Output = Result<QueryPage<MemberReadProjection>, QueryPortError>>;
}
