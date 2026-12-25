use super::{RestoreRequest, check_restore, restore};
use crate::key_file::{self, PlaidKeys};
use crate::ops::{Agent, Caller, OpError};
use crate::plaid::Environment;
use crate::secret::Secret;
use crate::storage::testing::{add_account, add_connection};
use crate::storage::{self, DATABASE_FILE, Database, KeyId, KeyKind, Opened};
use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;

fn at(minutes: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
        + jiff::SignedDuration::from_mins(minutes)
}

/// A data folder whose database held the Sandbox connection `item-a` when the backup `backup` was made, and has since gained the connection `item-b` with one account.
struct Fixture {
    database: Arc<Database>,
    dir: TempDir,
    backup: PathBuf,
    later: storage::ConnectionId,
    later_account: storage::AccountId,
}

async fn setup() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    add_connection(&path, "item-a", "sentinel-token-a");
    let backup = database
        .backup(&dir.path().join("saved"), at(0))
        .await
        .unwrap();
    let later = add_connection(&path, "item-b", "sentinel-token-b");
    let later_account = add_account(&path, later, "account-b");
    Fixture {
        database: Arc::new(database),
        dir,
        backup,
        later,
        later_account,
    }
}

impl Fixture {
    fn store_keys(&self, environment: Environment) {
        key_file::write(
            self.dir.path(),
            &PlaidKeys {
                environment,
                client_id: Secret::new("sentinel-client-id".to_owned()),
                secret: Secret::new("sentinel-secret".to_owned()),
            },
        )
        .unwrap();
    }

    fn request(&self, lose_connections: Vec<storage::ConnectionId>) -> RestoreRequest {
        RestoreRequest {
            file: self.backup.clone(),
            lose_connections,
        }
    }

    async fn check(&self, caller: Caller) -> Result<super::RestoreCheck, OpError> {
        check_restore(
            &self.database,
            caller,
            self.request(Vec::new()),
            self.dir.path(),
            at(60),
        )
        .await
    }

    /// Restores the backup, accepting the loss of the connection made after it, as the command does once the owner said yes.
    async fn restore(&self) -> Result<super::RestoreDone, OpError> {
        self.restore_accepting(vec![self.later]).await
    }

    async fn restore_accepting(
        &self,
        accepted: Vec<storage::ConnectionId>,
    ) -> Result<super::RestoreDone, OpError> {
        restore(
            &self.database,
            Caller::Owner,
            self.request(accepted),
            self.dir.path(),
            &self.dir.path().join("backups"),
            at(60),
        )
        .await
    }
}

#[tokio::test]
async fn the_check_names_each_connection_made_after_the_backup_and_says_it_is_lost_with_its_trial_slot()
 {
    let fixture = setup().await;
    let checked = fixture.check(Caller::Owner).await.unwrap();
    let ids: Vec<_> = checked
        .lost_connections
        .iter()
        .map(|lost| lost.id)
        .collect();
    assert_eq!(ids, [fixture.later]);
    let accounts: Vec<_> = checked.lost_connections[0]
        .accounts
        .iter()
        .map(|account| account.id)
        .collect();
    assert_eq!(accounts, [fixture.later_account]);
    let notice = super::lost_notice();
    assert_eq!(checked.notice, notice);
    assert!(notice.contains("Trial slot"), "{notice}");
    assert!(
        notice.contains("stays live at Plaid, and may keep being billed"),
        "{notice}"
    );
    assert!(
        notice.contains("run bagang bank remove <id> before the restore"),
        "{notice}"
    );
    assert!(
        notice.contains(&format!(
            "The backup the restore makes first still holds each listed connection, so restoring that file brings it back, but that file is kept only until {} newer backups made by later restores replace it.",
            storage::BEFORE_RESTORE_KEPT
        )),
        "{notice}"
    );
    assert!(
        notice.contains(
            "Once it is gone, the engine can neither bring a listed connection back nor remove it at Plaid."
        ),
        "{notice}"
    );
    let json = serde_json::to_string(&checked).unwrap();
    assert!(!json.contains("sentinel"), "{json}");
    assert!(!json.contains("item-"), "{json}");
}

#[tokio::test]
async fn a_backup_of_another_environment_than_the_stored_keys_is_refused_by_the_check_and_the_restore()
 {
    let fixture = setup().await;
    fixture.store_keys(Environment::Production);
    for error in [
        fixture.check(Caller::Owner).await.unwrap_err(),
        fixture.restore().await.unwrap_err(),
    ] {
        assert!(
            matches!(
                error,
                OpError::BackupEnvironmentMismatch {
                    backup: Environment::Sandbox,
                    keys: Environment::Production
                }
            ),
            "{error}"
        );
        assert_eq!(error.code(), "backup_environment_mismatch");
        let shown = format!("{error} {}", error.hint());
        assert!(!shown.contains("sentinel"), "{shown}");
    }
    assert!(!fixture.dir.path().join("backups").exists());
}

#[tokio::test]
async fn a_backup_of_the_stored_keys_environment_is_restored() {
    let fixture = setup().await;
    fixture.store_keys(Environment::Sandbox);
    assert_eq!(
        fixture
            .check(Caller::Owner)
            .await
            .unwrap()
            .lost_connections
            .len(),
        1
    );
    let restored = fixture.restore().await.unwrap();
    assert_eq!(restored.bank_keys_warning, None);
    assert_eq!(
        fixture.check(Caller::Owner).await.unwrap().lost_connections,
        []
    );
}

#[tokio::test]
async fn a_restored_bank_connection_with_no_stored_keys_is_answered_with_a_warning() {
    let fixture = setup().await;
    let restored = fixture.restore().await.unwrap();
    let warning = restored.bank_keys_warning.unwrap();
    assert_eq!(
        warning,
        "No Plaid keys are stored, so the bank connections of the restored database are not read. Store the keys with bagang bank keys."
    );
    let answer = serde_json::to_value(&restored).unwrap();
    assert_eq!(answer["bank_keys_warning"], warning);
}

#[tokio::test]
async fn an_unreadable_key_file_refuses_the_check_and_the_restore() {
    let fixture = setup().await;
    std::fs::write(
        fixture.dir.path().join(crate::data_folder::KEY_FILE),
        "not keys",
    )
    .unwrap();
    assert!(matches!(
        fixture.check(Caller::Owner).await.unwrap_err(),
        OpError::Internal(_)
    ));
    assert!(matches!(
        fixture.restore().await.unwrap_err(),
        OpError::Internal(_)
    ));
    assert!(!fixture.dir.path().join("backups").exists());
}

#[tokio::test]
async fn the_check_is_an_owner_command() {
    let fixture = setup().await;
    let agent = Caller::Agent(Agent {
        id: KeyId(1),
        name: "full-agent".to_owned(),
        kind: KeyKind::Full,
    });
    assert!(matches!(
        fixture.check(agent).await.unwrap_err(),
        OpError::NotAllowed
    ));
}

#[tokio::test]
async fn a_restore_that_loses_a_connection_the_request_does_not_accept_is_refused_with_its_code() {
    let fixture = setup().await;
    let error = fixture.restore_accepting(Vec::new()).await.unwrap_err();
    assert!(
        matches!(&error, OpError::RestoreLosesConnections { connections } if *connections == [fixture.later]),
        "{error}"
    );
    assert_eq!(error.code(), "restore_loses_connections");
    let shown = format!("{error} {}", error.hint());
    assert!(
        shown.contains(&format!("connection {}", fixture.later.0)),
        "{shown}"
    );
    assert!(shown.contains("--yes"), "{shown}");
    assert!(!shown.contains("sentinel"), "{shown}");
    assert!(!shown.contains("item-"), "{shown}");
    assert!(!fixture.dir.path().join("backups").exists());
    assert_eq!(
        fixture
            .check(Caller::Owner)
            .await
            .unwrap()
            .lost_connections
            .len(),
        1
    );
}

/// Stores a waiting sign-in of `kind` whose address stops working at `expires_at`.
async fn open_sign_in(
    fixture: &Fixture,
    kind: storage::SignInKind,
    expires_at: jiff::Timestamp,
) -> storage::SignInId {
    let new = storage::NewSignIn {
        kind,
        link_token: Secret::new("sentinel-link-token".to_owned()),
        url: Secret::new("https://hosted.plaid.example/link/1".to_owned()),
        expires_at,
        now: at(0),
    };
    let (session, _) = fixture.database.start_sign_in(new).await.unwrap().unwrap();
    session.id
}

/// The hint of the check and of the restore, both refused by the open sign-in.
async fn refused_hints(fixture: &Fixture) -> [String; 2] {
    let errors = [
        fixture.check(Caller::Owner).await.unwrap_err(),
        fixture.restore().await.unwrap_err(),
    ];
    errors.map(|error| {
        assert_eq!(error.code(), "sign_in_waiting");
        error.hint().to_string()
    })
}

#[tokio::test]
async fn a_restore_refused_by_an_open_sign_in_says_what_can_be_done_in_its_state() {
    let fixture = setup().await;
    let id = open_sign_in(&fixture, storage::SignInKind::Connect, at(61)).await;
    for hint in refused_hints(&fixture).await {
        assert!(hint.contains("open the address it shows"), "{hint}");
        assert!(!hint.contains("bagang bank repair"), "{hint}");
    }
    let held = storage::HeldConnection {
        access_token: Secret::new("sentinel-access-token".to_owned()),
        provider_item: "item-c".to_owned(),
    };
    let answering = fixture.database.sign_in_answered(id, held).await;
    assert!(answering.unwrap().unwrap());
    for hint in refused_hints(&fixture).await {
        assert!(hint.contains("run bagang bank connect"), "{hint}");
        assert!(!hint.contains("are left"), "{hint}");
        assert!(!hint.contains("bagang bank cancel"), "{hint}");
    }
}

#[tokio::test]
async fn a_restore_refused_by_an_open_repair_names_the_connection_it_repairs() {
    let fixture = setup().await;
    open_sign_in(&fixture, storage::SignInKind::Repair(fixture.later), at(61)).await;
    let repairs = format!("run bagang bank repair {} again", fixture.later.0);
    for hint in refused_hints(&fixture).await {
        assert!(hint.contains(&repairs), "{hint}");
        assert!(hint.contains("open the address it shows"), "{hint}");
        assert!(!hint.contains("bagang bank connect"), "{hint}");
    }
}

#[tokio::test]
async fn a_restore_refused_by_a_sign_in_whose_address_expired_names_only_the_command_of_its_kind() {
    let repairs = "bagang bank repair";
    let connects = "bagang bank connect";
    for repair in [false, true] {
        let fixture = setup().await;
        let later = fixture.later;
        let (kind, again, never) = if repair {
            let again = format!("run {repairs} {} again only if", later.0);
            (storage::SignInKind::Repair(later), again, connects)
        } else {
            let again = format!("run {connects} again only if");
            (storage::SignInKind::Connect, again, repairs)
        };
        open_sign_in(&fixture, kind, at(60)).await;
        for hint in refused_hints(&fixture).await {
            assert!(hint.contains("its address no longer works"), "{hint}");
            assert!(
                hint.contains("if you finished at the bank, do not cancel it"),
                "{hint}"
            );
            assert!(!hint.contains("open the address"), "{hint}");
            assert!(!hint.contains("same command"), "{hint}");
            assert!(hint.contains(&again), "{hint}");
            assert!(!hint.contains(never), "{hint}");
        }
    }
}
