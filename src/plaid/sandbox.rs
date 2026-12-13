//! Test-only helpers for the live Sandbox round trip: stub, replaced by the implementation once its tests fail.

use super::{PlaidClient, PlaidCode, PlaidError};
use crate::key_file::PlaidKeys;
use crate::ops::OpError;
use crate::secret::Secret;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Default)]
pub(crate) struct Recorder {}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RecordError {
    #[error("not json")]
    NotJson,
    #[error("remains")]
    Remains,
    #[error("io")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl Recorder {
    pub(crate) fn write(&self, _dir: &Path, _keys: &[&Secret]) -> Result<usize, RecordError> {
        todo!()
    }
}

pub(crate) fn scrub(
    _bodies: &[serde_json::Value],
    _keys: &[&Secret],
) -> Result<Vec<String>, RecordError> {
    todo!()
}

impl PlaidClient {
    pub(crate) fn recording(self, _recorder: Arc<Recorder>) -> Self {
        todo!()
    }

    pub(super) fn tap(&self, _path: &str, _status: reqwest::StatusCode, _body: &[u8]) {}

    pub(crate) async fn sandbox_public_token(&self) -> Result<Secret, PlaidError> {
        todo!()
    }

    pub(crate) async fn sandbox_reset_login(
        &self,
        _access_token: &Secret,
    ) -> Result<(), PlaidError> {
        todo!()
    }

    pub(crate) async fn refresh_transactions(
        &self,
        _access_token: &Secret,
    ) -> Result<(), PlaidError> {
        todo!()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Fail(PlaidCode);

impl Fail {
    pub(crate) fn new(_code: &str) -> Self {
        todo!()
    }

    pub(crate) fn code(&self) -> &str {
        self.0.as_str()
    }
}

impl From<PlaidError> for Fail {
    fn from(_error: PlaidError) -> Self {
        todo!()
    }
}

impl From<OpError> for Fail {
    fn from(_error: OpError) -> Self {
        todo!()
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Leg {
    Setup,
    Connect,
    FirstSync,
    PendingPosts,
    Repair,
    Remove,
    Record,
}

pub(crate) fn line(_leg: Leg, _result: &Result<(), Fail>) -> String {
    todo!()
}

pub(crate) fn sandbox_keys(_dir: Option<&Path>) -> Result<PlaidKeys, Fail> {
    todo!()
}

#[cfg(test)]
mod tests;
