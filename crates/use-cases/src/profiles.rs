use crate::error::ApplicationError;
use application_ports::CommandExecutionEvidence;
use application_ports::profiles::{
    ProfileApplicationPort, ProfileCreateClientContextPort, ProfileCreateWrite, ProfilePortError,
    ProfilePortErrorClass, ProfileReadModel, ProfileRenameWrite, ProfileReplayDecision,
    ProfileReplayReceipt,
};
use client_domain::ProfileClientAssignment;
use contracts::ProblemCode;
use core::fmt;
use identity_access_domain::{
    AuthorizationDecision, Membership, MembershipRole, ProfileCapability, ProfileGrant,
    authorize_profile,
};
use profile_domain::{BrowserProfile, ProfileName, ProfileStatus};
use profile_platform_primitives::{
    ActorContext, AggregateVersion, AssignmentId, ClientId, DeviceId, GenerationId, ProfileId,
};

const PROFILE_CREATE_COMMAND: &str = "profile.create";
const PROFILE_RENAME_COMMAND: &str = "profile.rename";
const PROFILE_CREATED_EVENT_PAYLOAD: &str = "{}";
const PROFILE_CREATE_ASSIGNMENT_REASON: &str = "Created from the client card";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateProfileAttachment {
    client_id: ClientId,
    assignment_id: AssignmentId,
}

impl CreateProfileAttachment {
    #[must_use]
    pub const fn new(client_id: ClientId, assignment_id: AssignmentId) -> Self {
        Self {
            client_id,
            assignment_id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecuteCreateProfileCommand {
    profile_id: ProfileId,
    display_name: ProfileName,
    attachment: Option<CreateProfileAttachment>,
    evidence: CommandExecutionEvidence,
}

impl ExecuteCreateProfileCommand {
    #[must_use]
    pub const fn new(
        profile_id: ProfileId,
        display_name: ProfileName,
        evidence: CommandExecutionEvidence,
    ) -> Self {
        Self {
            profile_id,
            display_name,
            attachment: None,
            evidence,
        }
    }

    #[must_use]
    pub fn with_attachment(mut self, attachment: CreateProfileAttachment) -> Self {
        self.attachment = Some(attachment);
        self
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileMutationOutcome {
    result_code: String,
    resource_id: String,
    aggregate_version: AggregateVersion,
    replayed: bool,
}

impl ProfileMutationOutcome {
    #[must_use]
    pub fn result_code(&self) -> &str {
        &self.result_code
    }

    #[must_use]
    pub fn resource_id(&self) -> &str {
        &self.resource_id
    }

    #[must_use]
    pub const fn aggregate_version(&self) -> AggregateVersion {
        self.aggregate_version
    }

    #[must_use]
    pub const fn replayed(&self) -> bool {
        self.replayed
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileDetails {
    profile_id: ProfileId,
    display_name: String,
    status: ProfileStatus,
    version: AggregateVersion,
    metadata_version: AggregateVersion,
    active_generation_id: Option<GenerationId>,
    linked_client_id: Option<ClientId>,
}

impl ProfileDetails {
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
    pub const fn active_generation_id(&self) -> Option<&GenerationId> {
        self.active_generation_id.as_ref()
    }

    #[must_use]
    pub const fn linked_client_id(&self) -> Option<&ClientId> {
        self.linked_client_id.as_ref()
    }
}

impl From<ProfileReadModel> for ProfileDetails {
    fn from(value: ProfileReadModel) -> Self {
        Self {
            profile_id: value.profile_id().clone(),
            display_name: value.display_name().to_owned(),
            status: value.status(),
            version: value.version(),
            metadata_version: value.metadata_version(),
            active_generation_id: value.active_generation_id().cloned(),
            linked_client_id: value.linked_client_id().cloned(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileOperationError {
    NotFound,
    Conflict,
    VersionConflict,
    IntegrityFailure,
    InternalFailure,
    DependencyUnavailable,
}

impl fmt::Display for ProfileOperationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotFound => "profile not found",
            Self::Conflict => "profile command conflict",
            Self::VersionConflict => "profile version conflict",
            Self::IntegrityFailure => "profile data integrity failure",
            Self::InternalFailure => "profile application internal failure",
            Self::DependencyUnavailable => "profile dependency unavailable",
        })
    }
}

impl std::error::Error for ProfileOperationError {}

pub const fn authorize_profile_create(role: MembershipRole) -> Result<(), ProfileOperationError> {
    match role {
        MembershipRole::TenantOwner | MembershipRole::Member => Ok(()),
    }
}

pub async fn execute_create_profile<P: ProfileApplicationPort + ProfileCreateClientContextPort>(
    actor: &ActorContext,
    role: MembershipRole,
    port: &P,
    command: ExecuteCreateProfileCommand,
) -> Result<ProfileMutationOutcome, ProfileOperationError> {
    authorize_profile_create(role)?;

    // The attachment is an administrative mutation. An ordinary unlinked
    // Profile creation deliberately remains ACTIVE-member self-service.
    if command.attachment.is_some() && role != MembershipRole::TenantOwner {
        return Err(ProfileOperationError::NotFound);
    }

    let result_version = if command.attachment.is_some() {
        AggregateVersion::INITIAL
            .next()
            .map_err(|_| ProfileOperationError::InternalFailure)?
    } else {
        AggregateVersion::INITIAL
    };

    let profile =
        BrowserProfile::create(actor.tenant_scope().tenant_id().clone(), command.profile_id);

    match port
        .decide_replay(actor, PROFILE_CREATE_COMMAND, &command.evidence)
        .await
        .map_err(map_profile_port_error)?
    {
        ProfileReplayDecision::Miss => {}
        ProfileReplayDecision::Replay(receipt) => {
            return Ok(replay_outcome(&profile, &receipt, result_version));
        }
        ProfileReplayDecision::Conflict => return Err(ProfileOperationError::Conflict),
    }

    let mut write = ProfileCreateWrite::new(
        profile,
        command.display_name,
        command.evidence,
        PROFILE_CREATED_EVENT_PAYLOAD,
    );
    if let Some(attachment) = command.attachment {
        let client = port
            .load_create_client(actor.tenant_scope(), &attachment.client_id)
            .await
            .map_err(map_profile_port_error)?
            .ok_or(ProfileOperationError::NotFound)?;
        let assignment = ProfileClientAssignment::assign(
            actor.tenant_scope().tenant_id(),
            attachment.assignment_id,
            write.profile().profile_id().clone(),
            &client,
            actor.actor_id().clone(),
            write.evidence().now(),
            PROFILE_CREATE_ASSIGNMENT_REASON,
        )
        .map_err(|_| ProfileOperationError::Conflict)?;
        write = write.with_assignment(assignment);
    }
    match port.create_profile(actor, &write).await {
        Ok(()) => Ok(ProfileMutationOutcome {
            result_code: "created".to_owned(),
            resource_id: write.profile().profile_id().as_str().to_owned(),
            aggregate_version: result_version,
            replayed: false,
        }),
        Err(error) if error.class() == ProfilePortErrorClass::Conflict => {
            match port
                .decide_replay(actor, PROFILE_CREATE_COMMAND, write.evidence())
                .await
                .map_err(map_profile_port_error)?
            {
                ProfileReplayDecision::Replay(receipt) => {
                    Ok(replay_outcome(write.profile(), &receipt, result_version))
                }
                ProfileReplayDecision::Miss | ProfileReplayDecision::Conflict => {
                    Err(ProfileOperationError::Conflict)
                }
            }
        }
        Err(error) => Err(map_profile_port_error(error)),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecuteRenameProfileCommand {
    pub profile_id: ProfileId,
    pub display_name: ProfileName,
    pub expected_metadata_version: AggregateVersion,
    pub evidence: CommandExecutionEvidence,
}

pub async fn execute_rename_profile<P: ProfileApplicationPort>(
    actor: &ActorContext,
    role: MembershipRole,
    port: &P,
    command: ExecuteRenameProfileCommand,
) -> Result<ProfileMutationOutcome, ProfileOperationError> {
    if role != MembershipRole::TenantOwner {
        return Err(ProfileOperationError::NotFound);
    }
    let next_version = command
        .expected_metadata_version
        .next()
        .map_err(|_| ProfileOperationError::Conflict)?;
    let profile_id = command.profile_id.as_str().to_owned();
    match port
        .decide_replay(actor, PROFILE_RENAME_COMMAND, &command.evidence)
        .await
        .map_err(map_profile_port_error)?
    {
        ProfileReplayDecision::Replay(receipt) => {
            return Ok(ProfileMutationOutcome {
                result_code: receipt.result_code().to_owned(),
                resource_id: receipt.result_reference().unwrap_or(&profile_id).to_owned(),
                aggregate_version: next_version,
                replayed: true,
            });
        }
        ProfileReplayDecision::Conflict => return Err(ProfileOperationError::Conflict),
        ProfileReplayDecision::Miss => {}
    }
    let write = ProfileRenameWrite::new(
        command.profile_id,
        command.display_name,
        command.expected_metadata_version,
        command.evidence,
        "{}",
    );
    match port.rename_profile(actor, &write).await {
        Ok(()) => Ok(ProfileMutationOutcome {
            result_code: "renamed".to_owned(),
            resource_id: profile_id,
            aggregate_version: next_version,
            replayed: false,
        }),
        Err(error) if error.class() == ProfilePortErrorClass::Conflict => {
            match port
                .decide_replay(actor, PROFILE_RENAME_COMMAND, write.evidence())
                .await
                .map_err(map_profile_port_error)?
            {
                ProfileReplayDecision::Replay(receipt) => Ok(ProfileMutationOutcome {
                    result_code: receipt.result_code().to_owned(),
                    resource_id: receipt.result_reference().unwrap_or(&profile_id).to_owned(),
                    aggregate_version: next_version,
                    replayed: true,
                }),
                _ => Err(ProfileOperationError::Conflict),
            }
        }
        Err(error) => Err(map_profile_port_error(error)),
    }
}

pub async fn get_visible_profile<P: ProfileApplicationPort>(
    actor: &ActorContext,
    role: MembershipRole,
    port: &P,
    profile_id: &ProfileId,
) -> Result<ProfileDetails, ProfileOperationError> {
    port.find_visible_profile(actor.tenant_scope(), actor.actor_id(), role, profile_id)
        .await
        .map_err(map_profile_port_error)?
        .map(ProfileDetails::from)
        .ok_or(ProfileOperationError::NotFound)
}

fn replay_outcome(
    profile: &BrowserProfile,
    receipt: &ProfileReplayReceipt,
    version: AggregateVersion,
) -> ProfileMutationOutcome {
    ProfileMutationOutcome {
        result_code: receipt.result_code().to_owned(),
        resource_id: receipt
            .result_reference()
            .unwrap_or(profile.profile_id().as_str())
            .to_owned(),
        aggregate_version: version,
        replayed: true,
    }
}

fn map_profile_port_error(error: ProfilePortError) -> ProfileOperationError {
    match error.class() {
        ProfilePortErrorClass::Conflict => ProfileOperationError::Conflict,
        ProfilePortErrorClass::VersionConflict => ProfileOperationError::VersionConflict,
        ProfilePortErrorClass::IntegrityFailure => ProfileOperationError::IntegrityFailure,
        ProfilePortErrorClass::InternalFailure => ProfileOperationError::InternalFailure,
        ProfilePortErrorClass::DependencyUnavailable => {
            ProfileOperationError::DependencyUnavailable
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenProfileCommand {
    profile_id: ProfileId,
    device_id: DeviceId,
}

impl OpenProfileCommand {
    #[must_use]
    pub const fn new(profile_id: ProfileId, device_id: DeviceId) -> Self {
        Self {
            profile_id,
            device_id,
        }
    }

    #[must_use]
    pub const fn profile_id(&self) -> &ProfileId {
        &self.profile_id
    }

    #[must_use]
    pub const fn device_id(&self) -> &DeviceId {
        &self.device_id
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenProfileDecision {
    profile_id: ProfileId,
    device_id: DeviceId,
}

impl OpenProfileDecision {
    #[must_use]
    pub const fn profile_id(&self) -> &ProfileId {
        &self.profile_id
    }

    #[must_use]
    pub const fn device_id(&self) -> &DeviceId {
        &self.device_id
    }
}

pub fn decide_open_profile(
    actor: &ActorContext,
    membership: &Membership,
    grant: Option<&ProfileGrant>,
    profile: &BrowserProfile,
    command: OpenProfileCommand,
) -> Result<OpenProfileDecision, ApplicationError> {
    if actor.tenant_scope().tenant_id() != profile.tenant_id()
        || command.profile_id() != profile.profile_id()
    {
        return Err(ApplicationError::new(ProblemCode::NotFound));
    }

    if authorize_profile(
        actor,
        membership,
        profile.profile_id(),
        grant,
        ProfileCapability::Operate,
    ) != AuthorizationDecision::Allowed
    {
        return Err(ApplicationError::new(ProblemCode::NotFound));
    }

    if profile.status() != ProfileStatus::Ready || profile.active_generation_id().is_none() {
        return Err(ApplicationError::new(ProblemCode::InvalidState));
    }

    Ok(OpenProfileDecision {
        profile_id: command.profile_id,
        device_id: command.device_id,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        CreateProfileAttachment, ExecuteCreateProfileCommand, OpenProfileCommand,
        authorize_profile_create, decide_open_profile, execute_create_profile, get_visible_profile,
    };
    use crate::error::ApplicationError;
    use application_ports::CommandExecutionEvidence;
    use application_ports::profiles::{
        ProfileApplicationPort, ProfileCreateClientContextPort, ProfileCreateWrite,
        ProfilePortError, ProfilePortErrorClass, ProfileReadModel, ProfileRenameWrite,
        ProfileReplayDecision, ProfileReplayReceipt,
    };
    use client_domain::{ClientKind, ClientRecord, ClientStatus};
    use contracts::ProblemCode;
    use identity_access_domain::{
        Membership, MembershipRole, MembershipStatus, ProfileGrant, ProfileGrantRole,
    };
    use profile_domain::{
        BrowserProfile, GenerationVerification, ProfileGeneration, ProfileName, ProfileStatus,
    };
    use profile_platform_primitives::{
        ActorContext, ActorId, AggregateVersion, AssignmentId, AuditEventId, ClientId,
        CorrelationId, DeviceId, GenerationId, IdempotencyKey, OutboxEventId, PayloadFingerprint,
        ProfileId, TenantId, TenantScope, UnixMillis,
    };
    use std::cell::{Cell, RefCell};
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = Waker::noop();
        let mut context = Context::from_waker(waker);
        let mut future = Box::pin(future);
        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(output) => return output,
                Poll::Pending => std::hint::spin_loop(),
            }
        }
    }

    struct FakeProfilePort {
        replay: RefCell<Vec<ProfileReplayDecision>>,
        replay_calls: Cell<u32>,
        create_error: Cell<Option<ProfilePortErrorClass>>,
        create_calls: Cell<u32>,
        visible: RefCell<Option<ProfileReadModel>>,
        create_client: RefCell<Option<ClientRecord>>,
        client_reads: Cell<u32>,
        observed_assignment: RefCell<Option<(ClientId, AssignmentId)>>,
    }

    impl FakeProfilePort {
        fn new(replay: Vec<ProfileReplayDecision>) -> Self {
            Self {
                replay: RefCell::new(replay),
                replay_calls: Cell::new(0),
                create_error: Cell::new(None),
                create_calls: Cell::new(0),
                visible: RefCell::new(None),
                create_client: RefCell::new(None),
                client_reads: Cell::new(0),
                observed_assignment: RefCell::new(None),
            }
        }

        fn next_replay(&self) -> ProfileReplayDecision {
            let mut replay = self.replay.borrow_mut();
            if replay.is_empty() {
                ProfileReplayDecision::Miss
            } else {
                replay.remove(0)
            }
        }
    }

    impl ProfileApplicationPort for FakeProfilePort {
        async fn decide_replay(
            &self,
            _actor: &ActorContext,
            _command_name: &str,
            _evidence: &CommandExecutionEvidence,
        ) -> Result<ProfileReplayDecision, ProfilePortError> {
            self.replay_calls.set(self.replay_calls.get() + 1);
            Ok(self.next_replay())
        }

        async fn create_profile(
            &self,
            _actor: &ActorContext,
            write: &ProfileCreateWrite,
        ) -> Result<(), ProfilePortError> {
            self.create_calls.set(self.create_calls.get() + 1);
            self.observed_assignment
                .replace(write.assignment().map(|assignment| {
                    (
                        assignment.client_id().clone(),
                        assignment.assignment_id().clone(),
                    )
                }));
            match self.create_error.get() {
                Some(class) => Err(ProfilePortError::new(class)),
                None => Ok(()),
            }
        }

        async fn rename_profile(
            &self,
            _actor: &ActorContext,
            _write: &ProfileRenameWrite,
        ) -> Result<(), ProfilePortError> {
            Ok(())
        }

        async fn find_visible_profile(
            &self,
            _scope: &TenantScope,
            _actor_id: &ActorId,
            _role: MembershipRole,
            _profile_id: &ProfileId,
        ) -> Result<Option<ProfileReadModel>, ProfilePortError> {
            Ok(self.visible.borrow().clone())
        }
    }

    impl ProfileCreateClientContextPort for FakeProfilePort {
        async fn load_create_client(
            &self,
            _scope: &TenantScope,
            _client_id: &ClientId,
        ) -> Result<Option<ClientRecord>, ProfilePortError> {
            self.client_reads.set(self.client_reads.get() + 1);
            Ok(self.create_client.borrow().clone())
        }
    }

    fn actor() -> Result<ActorContext, Box<dyn std::error::Error>> {
        Ok(ActorContext::new(
            TenantScope::new(TenantId::parse("tenant_01JPROFILEAPP")?),
            ActorId::parse("actor_01JPROFILEAPP")?,
            CorrelationId::parse("corr_01JPROFILEAPP")?,
        ))
    }

    fn evidence() -> Result<CommandExecutionEvidence, Box<dyn std::error::Error>> {
        Ok(CommandExecutionEvidence::new(
            IdempotencyKey::parse("idem_01JPROFILEAPP")?,
            PayloadFingerprint::parse("a".repeat(64))?,
            AuditEventId::parse("audit_01JPROFILEAPP")?,
            OutboxEventId::parse("outbox_01JPROFILEAPP")?,
            UnixMillis::new(10),
            UnixMillis::new(20),
        ))
    }

    fn create_command() -> Result<ExecuteCreateProfileCommand, Box<dyn std::error::Error>> {
        Ok(ExecuteCreateProfileCommand::new(
            ProfileId::parse("profile_01JPROFILEAPP")?,
            ProfileName::parse("Test profile")?,
            evidence()?,
        ))
    }

    fn create_and_attach_command() -> Result<ExecuteCreateProfileCommand, Box<dyn std::error::Error>>
    {
        Ok(
            create_command()?.with_attachment(CreateProfileAttachment::new(
                ClientId::parse("client_01JPROFILEAPP")?,
                AssignmentId::parse("assignment_01JPROFILEAPP")?,
            )),
        )
    }

    fn create_client(
        status: ClientStatus,
        same_tenant: bool,
    ) -> Result<ClientRecord, Box<dyn std::error::Error>> {
        Ok(ClientRecord::restore(
            TenantId::parse(if same_tenant {
                "tenant_01JPROFILEAPP"
            } else {
                "tenant_01JOTHERAPP"
            })?,
            ClientId::parse("client_01JPROFILEAPP")?,
            AggregateVersion::INITIAL,
            ClientKind::Person,
            "Test client",
            status,
        )?)
    }

    #[test]
    fn create_authorization_accepts_owner_and_member_roles() {
        assert_eq!(
            authorize_profile_create(MembershipRole::TenantOwner),
            Ok(())
        );
        assert_eq!(authorize_profile_create(MembershipRole::Member), Ok(()));
    }

    #[test]
    fn owner_create_writes_once() -> Result<(), Box<dyn std::error::Error>> {
        let port = FakeProfilePort::new(vec![ProfileReplayDecision::Miss]);
        let outcome = block_on(execute_create_profile(
            &actor()?,
            MembershipRole::TenantOwner,
            &port,
            create_command()?,
        ))?;
        assert_eq!(outcome.result_code(), "created");
        assert!(!outcome.replayed());
        assert_eq!(outcome.aggregate_version(), AggregateVersion::INITIAL);
        assert_eq!(port.replay_calls.get(), 1);
        assert_eq!(port.create_calls.get(), 1);
        Ok(())
    }

    #[test]
    fn owner_create_and_attach_is_one_typed_write_with_metadata_version_two()
    -> Result<(), Box<dyn std::error::Error>> {
        let port = FakeProfilePort::new(vec![ProfileReplayDecision::Miss]);
        port.create_client
            .replace(Some(create_client(ClientStatus::Active, true)?));
        let outcome = block_on(execute_create_profile(
            &actor()?,
            MembershipRole::TenantOwner,
            &port,
            create_and_attach_command()?,
        ))?;
        assert_eq!(outcome.aggregate_version(), AggregateVersion::new(2)?);
        assert_eq!(outcome.result_code(), "created");
        assert_eq!(port.create_calls.get(), 1);
        assert_eq!(port.client_reads.get(), 1);
        assert_eq!(
            port.observed_assignment.borrow().as_ref(),
            Some(&(
                ClientId::parse("client_01JPROFILEAPP")?,
                AssignmentId::parse("assignment_01JPROFILEAPP")?,
            ))
        );
        Ok(())
    }

    #[test]
    fn exact_create_and_attach_replay_never_rechecks_client_or_writes()
    -> Result<(), Box<dyn std::error::Error>> {
        let port = FakeProfilePort::new(vec![ProfileReplayDecision::Replay(
            ProfileReplayReceipt::new("created", Some("profile_01JPROFILEAPP".to_owned())),
        )]);
        // Client may have been archived since the original successful command.
        port.create_client
            .replace(Some(create_client(ClientStatus::Archived, true)?));
        let outcome = block_on(execute_create_profile(
            &actor()?,
            MembershipRole::TenantOwner,
            &port,
            create_and_attach_command()?,
        ))?;
        assert!(outcome.replayed());
        assert_eq!(outcome.aggregate_version(), AggregateVersion::new(2)?);
        assert_eq!(port.client_reads.get(), 0);
        assert_eq!(port.create_calls.get(), 0);
        Ok(())
    }

    #[test]
    fn concurrent_duplicate_create_and_attach_recovers_exact_replay_at_version_two()
    -> Result<(), Box<dyn std::error::Error>> {
        let port = FakeProfilePort::new(vec![
            ProfileReplayDecision::Miss,
            ProfileReplayDecision::Replay(ProfileReplayReceipt::new(
                "created",
                Some("profile_01JPROFILEAPP".to_owned()),
            )),
        ]);
        port.create_client
            .replace(Some(create_client(ClientStatus::Active, true)?));
        port.create_error.set(Some(ProfilePortErrorClass::Conflict));
        let outcome = block_on(execute_create_profile(
            &actor()?,
            MembershipRole::TenantOwner,
            &port,
            create_and_attach_command()?,
        ))?;
        assert!(outcome.replayed());
        assert_eq!(outcome.aggregate_version(), AggregateVersion::new(2)?);
        assert_eq!(port.replay_calls.get(), 2);
        assert_eq!(port.create_calls.get(), 1);
        Ok(())
    }

    #[test]
    fn member_cannot_create_and_attach_but_can_create_unlinked()
    -> Result<(), Box<dyn std::error::Error>> {
        let port = FakeProfilePort::new(vec![ProfileReplayDecision::Miss]);
        let result = block_on(execute_create_profile(
            &actor()?,
            MembershipRole::Member,
            &port,
            create_and_attach_command()?,
        ));
        assert_eq!(result, Err(super::ProfileOperationError::NotFound));
        assert_eq!(port.replay_calls.get(), 0);
        assert_eq!(port.create_calls.get(), 0);
        assert_eq!(port.client_reads.get(), 0);
        let ordinary = block_on(execute_create_profile(
            &actor()?,
            MembershipRole::Member,
            &port,
            create_command()?,
        ))?;
        assert_eq!(ordinary.aggregate_version(), AggregateVersion::INITIAL);
        assert_eq!(port.create_calls.get(), 1);
        Ok(())
    }

    #[test]
    fn inactive_missing_or_cross_tenant_client_never_creates_a_profile()
    -> Result<(), Box<dyn std::error::Error>> {
        for (client, expected_error) in [
            (None, super::ProfileOperationError::NotFound),
            (
                Some(create_client(ClientStatus::Archived, true)?),
                super::ProfileOperationError::Conflict,
            ),
            (
                Some(create_client(ClientStatus::Active, false)?),
                super::ProfileOperationError::Conflict,
            ),
        ] {
            let port = FakeProfilePort::new(vec![ProfileReplayDecision::Miss]);
            port.create_client.replace(client);
            let result = block_on(execute_create_profile(
                &actor()?,
                MembershipRole::TenantOwner,
                &port,
                create_and_attach_command()?,
            ));
            assert_eq!(result, Err(expected_error));
            assert_eq!(port.create_calls.get(), 0);
            assert_eq!(port.client_reads.get(), 1);
        }
        Ok(())
    }

    #[test]
    fn member_create_reaches_the_single_atomic_write_boundary()
    -> Result<(), Box<dyn std::error::Error>> {
        let port = FakeProfilePort::new(vec![ProfileReplayDecision::Miss]);
        let outcome = block_on(execute_create_profile(
            &actor()?,
            MembershipRole::Member,
            &port,
            create_command()?,
        ))?;
        assert_eq!(outcome.result_code(), "created");
        assert!(!outcome.replayed());
        assert_eq!(outcome.aggregate_version(), AggregateVersion::INITIAL);
        assert_eq!(port.replay_calls.get(), 1);
        assert_eq!(port.create_calls.get(), 1);
        Ok(())
    }

    #[test]
    fn exact_replay_skips_write_and_preserves_receipt() -> Result<(), Box<dyn std::error::Error>> {
        let port = FakeProfilePort::new(vec![ProfileReplayDecision::Replay(
            ProfileReplayReceipt::new("created", Some("profile_existing".to_owned())),
        )]);
        let outcome = block_on(execute_create_profile(
            &actor()?,
            MembershipRole::Member,
            &port,
            create_command()?,
        ))?;
        assert!(outcome.replayed());
        assert_eq!(outcome.resource_id(), "profile_existing");
        assert_eq!(port.create_calls.get(), 0);
        Ok(())
    }

    #[test]
    fn concurrent_conflict_replays_only_after_exact_recheck()
    -> Result<(), Box<dyn std::error::Error>> {
        let port = FakeProfilePort::new(vec![
            ProfileReplayDecision::Miss,
            ProfileReplayDecision::Replay(ProfileReplayReceipt::new(
                "created",
                Some("profile_01JPROFILEAPP".to_owned()),
            )),
        ]);
        port.create_error.set(Some(ProfilePortErrorClass::Conflict));
        let outcome = block_on(execute_create_profile(
            &actor()?,
            MembershipRole::Member,
            &port,
            create_command()?,
        ))?;
        assert!(outcome.replayed());
        assert_eq!(port.replay_calls.get(), 2);
        assert_eq!(port.create_calls.get(), 1);
        Ok(())
    }

    #[test]
    fn visible_query_returns_typed_profile_view() -> Result<(), Box<dyn std::error::Error>> {
        let port = FakeProfilePort::new(Vec::new());
        port.visible.replace(Some(ProfileReadModel::new(
            ProfileId::parse("profile_01JPROFILEAPP")?,
            ProfileStatus::Ready,
            AggregateVersion::new(4)?,
            AggregateVersion::new(2)?,
            Some(GenerationId::parse("generation_01JPROFILEAPP")?),
            Some(ClientId::parse("client_01JPROFILEAPP")?),
            "Test profile".to_owned(),
        )));
        let profile_id = ProfileId::parse("profile_01JPROFILEAPP")?;
        let details = block_on(get_visible_profile(
            &actor()?,
            MembershipRole::Member,
            &port,
            &profile_id,
        ))?;
        assert_eq!(details.profile_id(), &profile_id);
        assert_eq!(details.status(), ProfileStatus::Ready);
        assert_eq!(details.version().value(), 4);
        assert_eq!(details.metadata_version().value(), 2);
        assert_eq!(
            details.active_generation_id().map(GenerationId::as_str),
            Some("generation_01JPROFILEAPP")
        );
        assert_eq!(
            details.linked_client_id().map(ClientId::as_str),
            Some("client_01JPROFILEAPP")
        );
        Ok(())
    }

    struct Fixture {
        actor: ActorContext,
        membership: Membership,
        grant: ProfileGrant,
        profile: BrowserProfile,
    }

    fn fixture(role: ProfileGrantRole) -> Result<Fixture, Box<dyn std::error::Error>> {
        let tenant_id = TenantId::parse("tenant_01JUSECASE")?;
        let actor_id = ActorId::parse("actor_01JUSECASE")?;
        let profile_id = ProfileId::parse("profile_01JUSECASE")?;
        let actor = ActorContext::new(
            TenantScope::new(tenant_id.clone()),
            actor_id.clone(),
            CorrelationId::parse("corr_01JUSECASE")?,
        );
        let membership = Membership::new(
            tenant_id.clone(),
            actor_id.clone(),
            MembershipRole::Member,
            MembershipStatus::Active,
        );
        let grant = ProfileGrant::new(tenant_id.clone(), actor_id, profile_id.clone(), role);
        let mut profile = BrowserProfile::create(tenant_id.clone(), profile_id.clone());
        let generation = ProfileGeneration::new(
            tenant_id,
            profile_id,
            GenerationId::parse("generation_01JUSECASE")?,
            GenerationVerification::Verified,
        );
        profile.activate_generation(&generation)?;
        Ok(Fixture {
            actor,
            membership,
            grant,
            profile,
        })
    }

    #[test]
    fn operator_can_open_profile_with_verified_active_generation()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(ProfileGrantRole::Operator)?;
        let decision = decide_open_profile(
            &fixture.actor,
            &fixture.membership,
            Some(&fixture.grant),
            &fixture.profile,
            OpenProfileCommand::new(
                fixture.profile.profile_id().clone(),
                DeviceId::parse("device_01JUSECASE")?,
            ),
        )?;
        assert_eq!(decision.profile_id(), fixture.profile.profile_id());
        assert!(fixture.profile.active_generation_id().is_some());
        Ok(())
    }

    #[test]
    fn viewer_cannot_open_profile() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(ProfileGrantRole::Viewer)?;
        assert_eq!(
            decide_open_profile(
                &fixture.actor,
                &fixture.membership,
                Some(&fixture.grant),
                &fixture.profile,
                OpenProfileCommand::new(
                    fixture.profile.profile_id().clone(),
                    DeviceId::parse("device_01JUSECASE")?,
                ),
            ),
            Err(ApplicationError::new(ProblemCode::NotFound))
        );
        Ok(())
    }

    #[test]
    fn profile_without_active_generation_is_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(ProfileGrantRole::Operator)?;
        let draft = BrowserProfile::create(
            fixture.profile.tenant_id().clone(),
            fixture.profile.profile_id().clone(),
        );
        assert_eq!(
            decide_open_profile(
                &fixture.actor,
                &fixture.membership,
                Some(&fixture.grant),
                &draft,
                OpenProfileCommand::new(
                    draft.profile_id().clone(),
                    DeviceId::parse("device_01JUSECASE")?,
                ),
            ),
            Err(ApplicationError::new(ProblemCode::InvalidState))
        );
        Ok(())
    }

    #[test]
    fn non_ready_profile_is_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let mut fixture = fixture(ProfileGrantRole::Operator)?;
        fixture.profile.transition(ProfileStatus::InUse)?;
        assert_eq!(
            decide_open_profile(
                &fixture.actor,
                &fixture.membership,
                Some(&fixture.grant),
                &fixture.profile,
                OpenProfileCommand::new(
                    fixture.profile.profile_id().clone(),
                    DeviceId::parse("device_01JUSECASE")?,
                ),
            ),
            Err(ApplicationError::new(ProblemCode::InvalidState))
        );
        Ok(())
    }
}
