use super::{LOST_NOTICE, RestoreRequest, check_restore, restore};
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

    fn request(&self) -> RestoreRequest {
        RestoreRequest {
            file: self.backup.clone(),
        }
    }

    async fn check(&self, caller: Caller) -> Result<super::RestoreCheck, OpError> {
        check_restore(&self.database, caller, self.request(), self.dir.path()).await
    }

    async fn restore(&self) -> Result<super::RestoreDone, OpError> {
        restore(
            &self.database,
            Caller::Owner,
            self.request(),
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
    assert_eq!(checked.notice, LOST_NOTICE);
    assert!(LOST_NOTICE.contains("Trial slot"), "{LOST_NOTICE}");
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
    fixture.restore().await.unwrap();
    assert_eq!(
        fixture.check(Caller::Owner).await.unwrap().lost_connections,
        []
    );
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
