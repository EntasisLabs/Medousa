//! Native turn correlation. Claims and exact grants still own admission.
use super::*;
use medousa_types::{AuthorityId, SessionId, SessionRef, coordination::ExternalPeerRuntime};

const NATIVE_INDEX: &str = "native-sessions-v1";

#[derive(Clone, Copy)]
enum NativeSessionRole {
    Owner,
    Execution,
}

impl NativeSessionRole {
    fn session(self, request: &ExternalPeerAssignmentRequest) -> &SessionRef {
        match self {
            Self::Owner => &request.owner_session,
            Self::Execution => &request.execution_session,
        }
    }

    fn bucket(self, authority: &AuthorityId, session: &SessionId) -> Result<String> {
        let kind = match self {
            Self::Owner => "owner-session",
            Self::Execution => "execution-session",
        };
        Ok(object_path(
            &CoordinationStore::native_coder_scope(authority),
            kind,
            session.as_str(),
        )?
        .file_name()
        .to_owned())
    }
}

impl CoordinationStore {
    /// Held by the daemon executing this native turn through its durable receipt.
    /// Reacquiring after a crash proves that this process-owned Coder has stopped.
    pub fn try_native_execution_lock(
        &self,
        binding: &ExternalPeerAssignmentBinding,
    ) -> Result<Option<std::fs::File>> {
        let lock = self.root.open_lock_file(&object_path(
            &binding.channel,
            "native-execution-lock",
            &binding.assignment_id,
        )?)?;
        match fs2::FileExt::try_lock_exclusive(&lock) {
            Ok(()) => Ok(Some(lock)),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn native_coder_scope(authority: &AuthorityId) -> CoordinationChannelRef {
        CoordinationChannelRef {
            authority_id: authority.clone(),
            channel_id: "native-coder-turns".into(),
        }
    }

    pub fn record_native_coder(
        &self,
        turn_id: &str,
        request: &ExternalPeerAssignmentRequest,
    ) -> Result<()> {
        if request.target.runtime != ExternalPeerRuntime::Medousa
            || turn_id != format!("medousa_coder_{}", request.assignment_id)
        {
            bail!("invalid native Coder correlation");
        }
        self.require_assignment_grant(request, chrono::Utc::now())?;
        // A session, unlike an assignment, can have many sequential turns. Fence
        // competing follow-ups across processes before publishing correlation.
        let scope = Self::native_coder_scope(&request.target.authority_id);
        let _session =
            self.work_assignment_lock(&scope, request.execution_session.session_id.as_str())?;
        if let Some(previous) = request.existing_agent_session_id.as_deref() {
            let prior = self.native_coder_reuse(request, previous)?;
            if request.execution_session != prior.execution_session {
                bail!("native Coder continuation changed its execution session");
            }
        }
        for active in self.indexed_native_requests(
            &request.target.authority_id,
            &request.execution_session.session_id,
            &request.owner_principal_id,
            NativeSessionRole::Execution,
        )? {
            if active.execution_session == request.execution_session
                && active.assignment_id != request.assignment_id
            {
                bail!("native Coder session already has an unresolved assignment");
            }
        }
        let path = object_path(
            &Self::native_coder_scope(&request.target.authority_id),
            "native-coder",
            turn_id,
        )?;
        self.index_native_request(request, &path)?;
        self.create(&path, request)?;
        self.root.sync_parent_of(&path)?;
        Ok(())
    }

    fn index_native_request(
        &self,
        request: &ExternalPeerAssignmentRequest,
        path: &StorePath,
    ) -> Result<()> {
        for (role, session) in [
            (NativeSessionRole::Owner, &request.owner_session),
            (NativeSessionRole::Execution, &request.execution_session),
        ] {
            let bucket = role.bucket(&request.target.authority_id, &session.session_id)?;
            self.publish_index_marker(NATIVE_INDEX, &bucket, path.file_name())?;
        }
        Ok(())
    }

    fn backfill_native_index(&self) -> Result<()> {
        let ready = StorePath::parse(&format!("{NATIVE_INDEX}/ready"))?;
        if self.root.is_file(&ready)? {
            return Ok(());
        }
        for name in self.record_names(&["nc1-"])? {
            let path = StorePath::parse(&name?)?;
            let request: ExternalPeerAssignmentRequest = self.read(&path)?;
            self.check_native_path(&request, &path)?;
            self.index_native_request(&request, &path)?;
        }
        self.root.atomic_write(&ready, b"1")?;
        self.root.sync_parent_of(&StorePath::parse(NATIVE_INDEX)?)?;
        Ok(())
    }

    fn check_native_path(
        &self,
        request: &ExternalPeerAssignmentRequest,
        path: &StorePath,
    ) -> Result<()> {
        let turn_id = format!("medousa_coder_{}", request.assignment_id);
        if object_path(
            &Self::native_coder_scope(&request.target.authority_id),
            "native-coder",
            &turn_id,
        )? != *path
        {
            bail!("native Coder discovery identity mismatch");
        }
        Ok(())
    }

    fn indexed_native_requests(
        &self,
        authority: &AuthorityId,
        session: &SessionId,
        owner: &str,
        role: NativeSessionRole,
    ) -> Result<Vec<ExternalPeerAssignmentRequest>> {
        self.backfill_native_index()?;
        let bucket = role.bucket(authority, session)?;
        let dir = match self
            .root
            .open_subroot(&StorePath::parse(&format!("{NATIVE_INDEX}/{bucket}"))?)
        {
            Ok(dir) => dir,
            Err(e) if e.is_not_found() => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut requests = Vec::new();
        for name in dir.root_names()? {
            let name = name?;
            if !name.starts_with("nc1-") {
                continue;
            }
            let path = StorePath::parse(&name)?;
            let request: ExternalPeerAssignmentRequest = match self.read(&path) {
                Ok(request) => request,
                Err(e)
                    if e.downcast_ref::<medousa_store::StoreRootError>()
                        .is_some_and(|e| e.is_not_found()) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            };
            self.check_native_path(&request, &path)?;
            if request.owner_principal_id != owner
                || &request.target.authority_id != authority
                || &role.session(&request).session_id != session
            {
                continue;
            }
            self.require_owner(&request.channel, owner)?;
            if matches!(role, NativeSessionRole::Execution)
                && self
                    .receipt_if_recorded(&request.channel, &request.assignment_id)?
                    .is_some()
            {
                dir.remove_file(&path)?;
                continue;
            }
            requests.push(request);
        }
        Ok(requests)
    }

    pub fn native_coder_sessions_for_owner_chat(
        &self,
        authority: &AuthorityId,
        session: &SessionId,
        owner: &str,
    ) -> Result<Vec<ExternalPeerAssignmentRequest>> {
        self.indexed_native_requests(authority, session, owner, NativeSessionRole::Owner)
    }

    /// Durable discovery, including completed sessions after daemon restart.
    pub fn native_coder_sessions(
        &self,
        authority: &AuthorityId,
        owner: &str,
    ) -> Result<Vec<ExternalPeerAssignmentRequest>> {
        let mut requests = Vec::new();
        for name in self.record_names(&["nc1-"])? {
            let name = name?;
            let request: ExternalPeerAssignmentRequest = self.read(&StorePath::parse(&name)?)?;
            if request.owner_principal_id == owner && request.target.authority_id == *authority {
                self.check_native_path(&request, &StorePath::parse(&name)?)?;
                self.require_owner(&request.channel, owner)?;
                requests.push(request);
            }
        }
        Ok(requests)
    }

    /// Reuse conversation context, never the old execution grant. Only the
    /// originating sender in the same project/channel/runtime can continue it.
    pub fn native_coder_reuse(
        &self,
        next: &ExternalPeerAssignmentRequest,
        previous_turn: &str,
    ) -> Result<ExternalPeerAssignmentRequest> {
        let previous = self.native_coder_request(&next.target.authority_id, previous_turn)?;
        if previous.owner_principal_id != next.owner_principal_id
            || previous.owner_session != next.owner_session
            || previous.channel != next.channel
            || previous.forge_work_id != next.forge_work_id
            || previous.target != next.target
            || previous.assignment_id == next.assignment_id
        {
            bail!("native Coder continuation must retain its owner, sender, project and runtime");
        }
        self.require_owner(&previous.channel, &next.owner_principal_id)?;
        let binding = self.peer(&previous.channel, &previous.assignment_id)?;
        if binding.agent_session_id != previous_turn
            || self
                .receipt_if_recorded(&previous.channel, &previous.assignment_id)?
                .is_none()
        {
            bail!("native Coder continuation requires a terminal assignment receipt");
        }
        Ok(previous)
    }

    pub fn native_coder_request(
        &self,
        authority: &AuthorityId,
        turn_id: &str,
    ) -> Result<ExternalPeerAssignmentRequest> {
        let request: ExternalPeerAssignmentRequest = self.read(&object_path(
            &Self::native_coder_scope(authority),
            "native-coder",
            turn_id,
        )?)?;
        if request.target.authority_id != *authority
            || request.target.runtime != ExternalPeerRuntime::Medousa
            || turn_id != format!("medousa_coder_{}", request.assignment_id)
        {
            bail!("native Coder correlation mismatch");
        }
        Ok(request)
    }
}
