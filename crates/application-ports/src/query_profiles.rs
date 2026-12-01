use crate::query::{QueryPage, QueryPageRequest, QueryPortError};
use core::future::Future;
pub use profile_domain::ProfileStatus;
use profile_platform_primitives::{
    ActorContext, AggregateVersion, ClientId, GenerationId, ProfileId,
};

/// A bounded server-side directory filter. Assignment is display data, never
/// authorization; the D1 owner still applies Profile grants before paging.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileDirectoryStatus {
    Active,
    Ready,
    InUse,
    Attention,
    Deleted,
    All,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileDirectoryInputError {
    InvalidStatus,
    InvalidSearch,
}

impl ProfileDirectoryStatus {
    pub fn parse(value: Option<&str>) -> Result<Self, ProfileDirectoryInputError> {
        match value.unwrap_or("ACTIVE") {
            "ACTIVE" => Ok(Self::Active),
            "READY" => Ok(Self::Ready),
            "IN_USE" => Ok(Self::InUse),
            "ATTENTION" => Ok(Self::Attention),
            "DELETED" => Ok(Self::Deleted),
            "ALL" => Ok(Self::All),
            _ => Err(ProfileDirectoryInputError::InvalidStatus),
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::Ready => "READY",
            Self::InUse => "IN_USE",
            Self::Attention => "ATTENTION",
            Self::Deleted => "DELETED",
            Self::All => "ALL",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileDirectoryFilter {
    search: String,
    status: ProfileDirectoryStatus,
}

impl ProfileDirectoryFilter {
    pub fn new(
        search: Option<&str>,
        status: ProfileDirectoryStatus,
    ) -> Result<Self, ProfileDirectoryInputError> {
        let search = search.unwrap_or_default().trim();
        // Keep the cursor context within the shared 512-byte bound, including
        // non-ASCII names. SQL matches the literal text, never LIKE wildcards.
        if search.len() > 160 || search.chars().count() > 80 || search.chars().any(char::is_control)
        {
            return Err(ProfileDirectoryInputError::InvalidSearch);
        }
        Ok(Self {
            search: search.to_owned(),
            status,
        })
    }

    #[must_use]
    pub fn search(&self) -> &str {
        &self.search
    }

    #[must_use]
    pub const fn status(&self) -> ProfileDirectoryStatus {
        self.status
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileReadProjection {
    profile_id: ProfileId,
    display_name: String,
    status: ProfileStatus,
    version: AggregateVersion,
    metadata_version: AggregateVersion,
    linked_client_id: Option<ClientId>,
    linked_client_name: Option<String>,
    active_generation_id: Option<GenerationId>,
    can_operate: bool,
}

impl ProfileReadProjection {
    #[must_use]
    pub const fn new(
        profile_id: ProfileId,
        status: ProfileStatus,
        version: AggregateVersion,
        metadata_version: AggregateVersion,
        linked_client_id: Option<ClientId>,
        active_generation_id: Option<GenerationId>,
        display_name: String,
    ) -> Self {
        Self {
            profile_id,
            display_name,
            status,
            version,
            metadata_version,
            linked_client_id,
            linked_client_name: None,
            active_generation_id,
            can_operate: false,
        }
    }

    #[must_use]
    pub const fn profile_id(&self) -> &ProfileId {
        &self.profile_id
    }

    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    #[must_use]
    pub const fn status(&self) -> ProfileStatus {
        self.status
    }

    #[must_use]
    pub const fn version(&self) -> AggregateVersion {
        self.version
    }

    #[must_use]
    pub const fn metadata_version(&self) -> AggregateVersion {
        self.metadata_version
    }

    #[must_use]
    pub const fn linked_client_id(&self) -> Option<&ClientId> {
        self.linked_client_id.as_ref()
    }

    #[must_use]
    pub fn linked_client_name(&self) -> Option<&str> {
        self.linked_client_name.as_deref()
    }

    #[must_use]
    pub const fn active_generation_id(&self) -> Option<&GenerationId> {
        self.active_generation_id.as_ref()
    }

    /// Display name independently authorized by the query owner, not by assignment.
    #[must_use]
    pub fn with_linked_client_name(mut self, linked_client_name: Option<String>) -> Self {
        self.linked_client_name = linked_client_name;
        self
    }

    /// Authorization already resolved by the query owner; never inferred by the UI.
    #[must_use]
    pub const fn with_can_operate(mut self, can_operate: bool) -> Self {
        self.can_operate = can_operate;
        self
    }

    #[must_use]
    pub const fn can_operate(&self) -> bool {
        self.can_operate
    }
}

pub trait ProfileReadModelPort {
    fn list_profiles(
        &self,
        actor: &ActorContext,
        page: &QueryPageRequest,
        filter: &ProfileDirectoryFilter,
    ) -> impl Future<Output = Result<QueryPage<ProfileReadProjection>, QueryPortError>>;
}

pub trait ClientProfileReadModelPort {
    fn list_profiles_for_client(
        &self,
        actor: &ActorContext,
        client_id: &ClientId,
        page: &QueryPageRequest,
    ) -> impl Future<Output = Result<QueryPage<ProfileReadProjection>, QueryPortError>>;
}

#[cfg(test)]
mod directory_filter_tests {
    use super::{ProfileDirectoryFilter, ProfileDirectoryInputError, ProfileDirectoryStatus};

    #[test]
    fn validates_bounded_literal_search_and_status() -> Result<(), ProfileDirectoryInputError> {
        assert_eq!(
            ProfileDirectoryStatus::parse(None),
            Ok(ProfileDirectoryStatus::Active)
        );
        assert_eq!(
            ProfileDirectoryStatus::parse(Some("DELETED")),
            Ok(ProfileDirectoryStatus::Deleted)
        );
        assert!(ProfileDirectoryStatus::parse(Some("deleted")).is_err());
        assert!(ProfileDirectoryStatus::parse(Some("READY OR 1=1")).is_err());

        let filter =
            ProfileDirectoryFilter::new(Some("  50%_ mailbox  "), ProfileDirectoryStatus::All)?;
        assert_eq!(filter.search(), "50%_ mailbox");
        assert_eq!(filter.status(), ProfileDirectoryStatus::All);
        assert!(
            ProfileDirectoryFilter::new(Some(&"a".repeat(81)), ProfileDirectoryStatus::Active)
                .is_err()
        );
        assert!(
            ProfileDirectoryFilter::new(Some(&"🟢".repeat(41)), ProfileDirectoryStatus::Active)
                .is_err()
        );
        assert!(ProfileDirectoryFilter::new(Some("a\nb"), ProfileDirectoryStatus::Active).is_err());
        Ok(())
    }
}
