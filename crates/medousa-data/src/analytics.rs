//! Private saved-query/chart binding. The service never stores any chart points.
use super::*;

// v1 is immutable. Introduce new versions explicitly; never reinterpret an
// existing binding using a different SQL statement.
const WEEKLY_V1: &str = "SELECT strftime('%Y-%W', at) AS week, count(*) AS signups \
                        FROM signups WHERE strftime('%Y-%W', at) IS NOT NULL \
                        GROUP BY 1 ORDER BY 1";

impl Workbench {
    pub fn saved_queries(
        &self,
        caller: &Caller,
        connection_id: &str,
    ) -> Result<DataSavedQueries, Error> {
        let state = self.0.lock().map_err(|_| Error::Unavailable)?;
        state.authorize_result(caller, connection_id)?.fixture()?;
        Ok(DataSavedQueries {
            queries: state.saved.iter().cloned().collect(),
        })
    }

    pub async fn save_weekly(
        &self,
        caller: &Caller,
        connection_id: &str,
    ) -> Result<DataSavedQuery, Error> {
        self.0
            .lock()
            .map_err(|_| Error::Unavailable)?
            .authorize_result(caller, connection_id)?
            .fixture()?;
        let request = weekly_request(connection_id, Uuid::new_v4().to_string(), 1)?;
        let (result, snapshot) = self.execute(caller, request, None).await?;
        chart_points(result)?;
        let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
        let profile = state.authorize_result(caller, connection_id)?;
        if snapshot.as_deref() != Some(&profile.fixture()?.snapshot_id) {
            return Err(Error::FixtureChanged);
        }
        Ok(state
            .saved
            .get_or_insert_with(|| DataSavedQuery {
                connection_id: connection_id.into(),
                query_id: Uuid::new_v4().to_string(),
                version: 1,
            })
            .clone())
    }

    pub async fn refresh_chart(
        &self,
        caller: &Caller,
        refresh: DataChartRefresh,
    ) -> Result<DataChart, Error> {
        // The HTTP owner can see chart points. Bots can refresh via the
        // separate status-only entry point, never via a row-bearing tool.
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        self.refresh(caller, refresh).await
    }

    async fn refresh(&self, caller: &Caller, req: DataChartRefresh) -> Result<DataChart, Error> {
        let request = weekly_request(&req.query.connection_id, req.run_id, req.query.version)?;
        let (result, snapshot_id) = self.execute(caller, request, Some(&req.query)).await?;
        let truncated = result.truncated;
        let points = chart_points(result)?;
        let refreshed_at_unix_ms = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|_| Error::Unavailable)?
            .as_millis()
            .try_into()
            .map_err(|_| Error::Unavailable)?;
        Ok(DataChart {
            query: req.query,
            refreshed_at_unix_ms,
            snapshot_id: snapshot_id.ok_or(Error::Unsupported)?,
            points,
            truncated,
        })
    }

    pub fn check_chart(&self, caller: &Caller, req: DataChartCheck) -> Result<DataChanged, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        let state = self.0.lock().map_err(|_| Error::Unavailable)?;
        let profile = state.authorize(caller, &req.query.connection_id)?;
        if state.saved.as_ref() != Some(&req.query)
            || profile.fixture()?.snapshot_id != req.snapshot_id
        {
            return Err(Error::Missing);
        }
        Ok(DataChanged { changed: false })
    }

    /// Re-snapshot the same closed fixture explicitly, without accepting a path
    /// from a refresh caller or weakening the normal identity check on runs.
    pub async fn reload_fixture(
        &self,
        caller: &Caller,
        connection_id: &str,
    ) -> Result<DataChanged, Error> {
        if caller != &Caller::Owner {
            return Err(Error::Denied);
        }
        let profile = {
            let mut state = self.0.lock().map_err(|_| Error::Unavailable)?;
            let profile = state.authorize(caller, connection_id)?;
            profile.fixture()?;
            if state.registering || state.active.is_some() {
                return Err(Error::Busy);
            }
            state.registering = true;
            profile
        };
        let workbench = self.clone();
        tokio::task::spawn_blocking(move || {
            let _reservation = Registration(workbench.clone());
            let next = profile.fixture()?.reload()?;
            let mut state = workbench.0.lock().map_err(|_| Error::Unavailable)?;
            state.authorize(&Caller::Owner, &profile.public.id)?;
            let entry = state
                .profiles
                .iter_mut()
                .find(|p| p.public.id == profile.public.id)
                .ok_or(Error::Missing)?;
            *entry = Arc::new(Profile {
                public: profile.public.clone(),
                backend: Backend::Sqlite(next),
            });
            Ok(DataChanged { changed: true })
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }

    /// Bounded computation on a host-authenticated Bot's behalf. An explicit
    /// result-context opt-in allows status and opaque references, not row or
    /// column values: ordinary tool results can be recorded by the agent loop.
    pub async fn agent_run(&self, caller: &Caller, request: DataRunRequest) -> Result<(), Error> {
        if !matches!(caller, Caller::Agent(_)) {
            return Err(Error::Denied);
        }
        self.execute(caller, request, None).await.map(|_| ())
    }

    pub async fn agent_refresh(
        &self,
        caller: &Caller,
        request: DataChartRefresh,
    ) -> Result<(), Error> {
        if !matches!(caller, Caller::Agent(_)) {
            return Err(Error::Denied);
        }
        self.refresh(caller, request).await.map(|_| ())
    }
}

fn weekly_request(
    connection_id: &str,
    run_id: String,
    version: u32,
) -> Result<DataRunRequest, Error> {
    let sql = match version {
        1 => WEEKLY_V1,
        _ => return Err(Error::Missing),
    };
    Ok(DataRunRequest {
        connection_id: connection_id.into(),
        run_id,
        operation: DataOperation::Query { sql: sql.into() },
    })
}

fn chart_points(result: DataResult) -> Result<Vec<DataChartPoint>, Error> {
    result
        .rows
        .into_iter()
        .map(|row| {
            let week = row
                .first()
                .and_then(|v| v.as_str())
                .ok_or(Error::Rejected)?
                .into();
            let signups = row.get(1).and_then(|v| v.as_u64()).ok_or(Error::Rejected)?;
            Ok(DataChartPoint { week, signups })
        })
        .collect()
}
