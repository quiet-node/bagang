//! The owner commands on category requests: `bagang request list`, `approve`, and `decline` (ADR-0009 decision 3).

use super::owner_command;
use crate::app::RequestCommand;
use crate::ops::{AnswerCategoryRequest, ListCategoryRequests};
use crate::settings::Settings;
use crate::storage::CategoryRequestId;
use std::process::ExitCode;

/// Runs `bagang request list`, `approve`, or `decline`, owner commands, as [`super::status`] does.
pub(crate) async fn request(
    settings: &Settings,
    command: RequestCommand,
) -> anyhow::Result<ExitCode> {
    match command {
        RequestCommand::List { cursor } => {
            let request = ListCategoryRequests {
                cursor: cursor.map(CategoryRequestId),
            };
            owner_command(settings, "list_category_requests", &request).await
        }
        RequestCommand::Approve { id } => {
            let request = AnswerCategoryRequest {
                id: CategoryRequestId(id),
            };
            owner_command(settings, "approve_category_request", &request).await
        }
        RequestCommand::Decline { id } => {
            let request = AnswerCategoryRequest {
                id: CategoryRequestId(id),
            };
            owner_command(settings, "decline_category_request", &request).await
        }
    }
}
