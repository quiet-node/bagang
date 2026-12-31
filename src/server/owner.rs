//! The owner router, mounted on the owner socket only (ADR-0010 decision 6). Its routes are `POST /owner/<command>`, and every request states the tool's version (ADR-0016 decision 13).

use super::{answer, refuse_while_newer, request, same_version};
use crate::ops::{self, Caller, OpError};
use crate::plaid::{Bank, PlaidClient, StandIn};
use crate::sign_in::SignIns;
use crate::storage::{Database, SafetyBackup};
use axum::body::Bytes;
use axum::extract::State;
use axum::middleware;
use axum::response::Response;
use axum::routing::post;
use axum::{Extension, Router};
use std::path::PathBuf;
use std::sync::Arc;

/// What the owner commands read besides the database: the data folder, the backups folder, the backup this server made before it upgraded the database, the local stand-in for Plaid if the settings name one, the client of the stored Plaid keys, and the tasks that watch bank sign-ins.
#[derive(Clone)]
pub(super) struct Facts {
    pub(super) data_dir: PathBuf,
    pub(super) backups: PathBuf,
    pub(super) upgrade: Option<SafetyBackup>,
    pub(super) plaid_stand_in: Option<StandIn>,
    pub(super) bank: Arc<Bank>,
    pub(super) sign_ins: Arc<SignIns>,
}

/// The owner router. The version check wraps every route and the fallback.
pub(super) fn router(database: Arc<Database>, facts: Facts) -> Router {
    Router::new()
        .route("/owner/create_key", post(create_key))
        .route("/owner/list_keys", post(list_keys))
        .route("/owner/remove_key", post(remove_key))
        .route("/owner/backup", post(backup))
        .route("/owner/list_accounts", post(list_accounts))
        .route(
            "/owner/accounts_and_sync_status",
            post(accounts_and_sync_status),
        )
        .route("/owner/create_account", post(create_account))
        .route("/owner/close_account", post(close_account))
        .route("/owner/set_plaid_keys", post(set_plaid_keys))
        .route("/owner/import_ofx", post(import_ofx))
        .route("/owner/connect_bank", post(connect_bank))
        .route("/owner/sign_in", post(sign_in))
        .route("/owner/answer_sign_in", post(answer_sign_in))
        .route("/owner/cancel_sign_in", post(cancel_sign_in))
        .route("/owner/repair_connection", post(repair_connection))
        .route(
            "/owner/check_remove_connection",
            post(check_remove_connection),
        )
        .route("/owner/remove_connection", post(remove_connection))
        .route("/owner/bank_accounts", post(bank_accounts))
        .route("/owner/correct_account", post(correct_account))
        .route("/owner/import_csv", post(import_csv))
        .route("/owner/exclude_import", post(exclude_import))
        .route(
            "/owner/list_category_requests",
            post(list_category_requests),
        )
        .route(
            "/owner/approve_category_request",
            post(approve_category_request),
        )
        .route(
            "/owner/decline_category_request",
            post(decline_category_request),
        )
        .route("/owner/owner_undo", post(owner_undo))
        // Every command above is refused while the database is newer than this engine; the three below still run, the restore's check with the restore (ADR-0017 decision 10).
        .route_layer(middleware::from_fn_with_state(
            Arc::clone(&database),
            refuse_while_newer,
        ))
        .route("/owner/status", post(status))
        .route("/owner/check_restore", post(check_restore))
        .route("/owner/restore", post(restore))
        .fallback(unknown)
        .layer(middleware::from_fn(same_version))
        .layer(Extension(Arc::new(facts)))
        .with_state(database)
}

async fn status(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => ops::status(&database, Caller::Owner, request, facts.upgrade.as_ref()).await,
        Err(error) => Err(error),
    };
    answer(result)
}

async fn backup(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::backup(
                &database,
                Caller::Owner,
                request,
                &facts.backups,
                jiff::Timestamp::now(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn accounts_and_sync_status(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::accounts_and_sync_status(
                &database,
                Caller::Owner,
                request,
                facts.bank.client().is_some(),
                jiff::Timestamp::now(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn unknown() -> Response {
    answer::<()>(Err(OpError::UnknownOperation))
}

async fn create_key(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::create_key(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn list_keys(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => ops::list_keys(&database, Caller::Owner, request).await,
        Err(error) => Err(error),
    };
    answer(result)
}

async fn remove_key(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::remove_key(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn check_restore(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            let now = jiff::Timestamp::now();
            ops::check_restore(&database, Caller::Owner, request, &facts.data_dir, now).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

/// Restores a backup, then takes up the bank sign-ins and removals at Plaid the database holds, as the server does at its start. Both run in a task of their own, so a client that leaves does not end them, and they are taken up after a failure too, as a restore can fail after the backup is in place.
async fn restore(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            let restoring = tokio::spawn(async move {
                let result = ops::restore(
                    &database,
                    Caller::Owner,
                    request,
                    &facts.data_dir,
                    &facts.backups,
                    jiff::Timestamp::now(),
                )
                .await;
                facts.sign_ins.resume().await;
                result
            });
            restoring
                .await
                .unwrap_or_else(|error| Err(OpError::Internal(Box::new(error))))
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn list_accounts(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => ops::list_accounts(&database, Caller::Owner, request).await,
        Err(error) => Err(error),
    };
    answer(result)
}

async fn create_account(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::create_account(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn close_account(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::close_account(
                &database,
                Caller::Owner,
                request,
                facts.bank.client().is_some(),
                jiff::Timestamp::now(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn set_plaid_keys(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::set_plaid_keys(
                &database,
                Caller::Owner,
                request,
                &facts.bank,
                &facts.data_dir,
                |keys| {
                    PlaidClient::new(
                        keys.environment,
                        facts.plaid_stand_in,
                        keys.client_id.clone(),
                        keys.secret.clone(),
                    )
                },
                jiff::Timestamp::now(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn import_ofx(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::import_ofx(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

/// Starts a connect in a task of its own, so a client that leaves neither lets keys of another environment in before the sign-in is stored nor leaves it unwatched.
async fn connect_bank(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            let connecting = tokio::spawn(async move {
                ops::connect_bank(
                    &database,
                    Caller::Owner,
                    request,
                    &facts.bank,
                    &facts.sign_ins,
                    jiff::Timestamp::now(),
                )
                .await
            });
            connecting
                .await
                .unwrap_or_else(|error| Err(OpError::Internal(Box::new(error))))
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn import_csv(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::import_csv(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn sign_in(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::sign_in(
                &database,
                Caller::Owner,
                request,
                &facts.bank,
                jiff::Timestamp::now(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

/// Answers a sign-in in a task of its own, so when it is refused, as its bank got a live connection meanwhile, the connection it made is removed at Plaid even after the client left.
async fn answer_sign_in(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            let answering = tokio::spawn(async move {
                let result = ops::answer_sign_in(
                    &database,
                    Caller::Owner,
                    request,
                    &facts.bank,
                    jiff::Timestamp::now(),
                )
                .await;
                if let Err(OpError::BankAlreadyConnected { .. } | OpError::ConnectionRemoved) =
                    result
                {
                    facts.sign_ins.resume().await;
                }
                result
            });
            answering
                .await
                .unwrap_or_else(|error| Err(OpError::Internal(Box::new(error))))
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn cancel_sign_in(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::cancel_sign_in(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn exclude_import(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::exclude_import(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

/// Starts a repair in a task of its own, as a connect is started.
async fn repair_connection(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            let repairing = tokio::spawn(async move {
                ops::repair_connection(
                    &database,
                    Caller::Owner,
                    request,
                    &facts.bank,
                    &facts.sign_ins,
                    jiff::Timestamp::now(),
                )
                .await
            });
            repairing
                .await
                .unwrap_or_else(|error| Err(OpError::Internal(Box::new(error))))
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn check_remove_connection(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => ops::check_remove_connection(&database, Caller::Owner, request).await,
        Err(error) => Err(error),
    };
    answer(result)
}

async fn remove_connection(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::remove_connection(
                &database,
                Caller::Owner,
                request,
                &facts.bank,
                jiff::Timestamp::now(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn bank_accounts(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => ops::bank_accounts(&database, Caller::Owner, request).await,
        Err(error) => Err(error),
    };
    answer(result)
}

async fn correct_account(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::correct_account(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn list_category_requests(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::list_category_requests(&database, Caller::Owner, request, jiff::Timestamp::now())
                .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn approve_category_request(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::approve_category_request(&database, Caller::Owner, request, jiff::Timestamp::now())
                .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn decline_category_request(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::decline_category_request(&database, Caller::Owner, request, jiff::Timestamp::now())
                .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn owner_undo(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::owner_undo(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}
