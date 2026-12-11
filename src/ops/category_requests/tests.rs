use super::{
    AnswerCategoryRequest, ListCategoryRequests, approve_category_request,
    decline_category_request, list_category_requests,
};
use crate::ops::categories_and_rules::Answer;
use crate::ops::{
    Agent, Caller, CategoriesRequest, Change, CreateKeyRequest, EditCategoriesRequest, OpError,
    UndoRequest, categories_and_rules, create_key, edit_categories, undo,
};
use crate::storage::{
    self, AnsweredBy, CategoryChange, CategoryId, CategoryKind, CategoryRequestId, DATABASE_FILE,
    Database, KeyKind, Merged, Opened, RequestState, testing,
};
use std::path::PathBuf;

const NOW: i64 = 1_765_000_000_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

fn at(ms: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(ms).unwrap()
}

/// A database and a full key's caller.
async fn setup() -> (tempfile::TempDir, PathBuf, Database, Caller) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let request = CreateKeyRequest {
        name: "claude".to_owned(),
        kind: KeyKind::Full,
    };
    let key = create_key(&database, Caller::Owner, request, at(NOW))
        .await
        .unwrap();
    let caller = Caller::Agent(Agent {
        id: key.id,
        name: key.name,
        kind: KeyKind::Full,
    });
    (dir, path, database, caller)
}

/// Holds a request from `caller` to create the spending category `name`, at the time `ms`.
async fn ask(database: &Database, caller: &Caller, name: &str, ms: i64) -> CategoryRequestId {
    let request = EditCategoriesRequest {
        change: Change::Create,
        category: None,
        into: None,
        name: Some(name.to_owned()),
        kind: Some(CategoryKind::Spending),
        preview: false,
    };
    edit_categories(database, caller.clone(), request, at(ms))
        .await
        .unwrap()
        .id
}

/// Holds a request from `caller` to merge `category` into `into`, at the time `ms`.
async fn ask_merge(
    database: &Database,
    caller: &Caller,
    category: i64,
    into: i64,
    ms: i64,
) -> CategoryRequestId {
    let request = EditCategoriesRequest {
        change: Change::Merge,
        category: Some(CategoryId(category)),
        into: Some(CategoryId(into)),
        name: None,
        kind: None,
        preview: false,
    };
    edit_categories(database, caller.clone(), request, at(ms))
        .await
        .unwrap()
        .id
}

/// Holds a request from `caller` to rename `category` to `name`, at the time `ms`.
async fn ask_rename(
    database: &Database,
    caller: &Caller,
    category: i64,
    name: &str,
    ms: i64,
) -> CategoryRequestId {
    let request = EditCategoriesRequest {
        change: Change::Rename,
        category: Some(CategoryId(category)),
        into: None,
        name: Some(name.to_owned()),
        kind: None,
        preview: false,
    };
    edit_categories(database, caller.clone(), request, at(ms))
        .await
        .unwrap()
        .id
}

fn id(id: CategoryRequestId) -> AnswerCategoryRequest {
    AnswerCategoryRequest { id }
}

#[tokio::test]
async fn the_owner_approves_a_request_and_its_category_is_created_in_an_owner_batch() {
    let (_dir, path, database, agent) = setup().await;
    let request = ask(&database, &agent, "Coffee", NOW).await;
    let approved = approve_category_request(&database, Caller::Owner, id(request), at(NOW))
        .await
        .unwrap();
    assert_eq!(approved.id, request);
    assert_eq!(approved.category.name, "Coffee");
    assert_eq!(approved.category.kind, CategoryKind::Spending);
    let listed = list_category_requests(
        &database,
        Caller::Owner,
        ListCategoryRequests::default(),
        at(NOW),
    )
    .await
    .unwrap();
    assert_eq!(listed.total, 1);
    assert_eq!(listed.cursor, None);
    assert_eq!(listed.requests[0].state, RequestState::Approved);
    assert_eq!(
        listed.requests[0].answered_by,
        Some(AnsweredBy::OwnerCommand)
    );
    assert_eq!(listed.requests[0].applied_by, Some(approved.batch));
    drop(database);
    let batches = testing::batches(&path);
    assert_eq!(
        (batches[2].actor.as_str(), batches[2].operation.as_str()),
        ("owner", "approve_category_request")
    );
}

#[tokio::test]
async fn the_owner_declines_a_request_and_no_category_is_created() {
    let (_dir, path, database, agent) = setup().await;
    let request = ask(&database, &agent, "Coffee", NOW).await;
    let categories = testing::categories(&path).len();
    let declined = decline_category_request(&database, Caller::Owner, id(request), at(NOW))
        .await
        .unwrap();
    assert_eq!(declined.id, request);
    drop(database);
    assert_eq!(testing::categories(&path).len(), categories);
    let batches = testing::batches(&path);
    assert_eq!(
        (batches[2].actor.as_str(), batches[2].operation.as_str()),
        ("owner", "decline_category_request")
    );
}

#[tokio::test]
async fn an_answer_sent_twice_is_refused_with_the_state_and_changes_nothing_more() {
    let (_dir, path, database, agent) = setup().await;
    let first = ask(&database, &agent, "Coffee", NOW).await;
    let second = ask(&database, &agent, "Rent", NOW).await;
    approve_category_request(&database, Caller::Owner, id(first), at(NOW))
        .await
        .unwrap();
    decline_category_request(&database, Caller::Owner, id(second), at(NOW))
        .await
        .unwrap();
    for (request, state) in [
        (first, RequestState::Approved),
        (second, RequestState::Declined),
    ] {
        let approve =
            approve_category_request(&database, Caller::Owner, id(request), at(NOW)).await;
        let decline =
            decline_category_request(&database, Caller::Owner, id(request), at(NOW)).await;
        for refused in [approve.map(drop), decline.map(drop)] {
            match refused {
                Err(OpError::CategoryRequestNotWaiting { id, state: found }) => {
                    assert_eq!((id, found), (request, state));
                }
                other => panic!("{other:?}"),
            }
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 5);
}

#[tokio::test]
async fn an_unknown_request_is_refused_with_its_code() {
    let (_dir, _path, database, _) = setup().await;
    let unknown = CategoryRequestId(7);
    assert!(matches!(
        approve_category_request(&database, Caller::Owner, id(unknown), at(NOW)).await,
        Err(OpError::CategoryRequestNotFound { id }) if id == unknown
    ));
    assert!(matches!(
        decline_category_request(&database, Caller::Owner, id(unknown), at(NOW)).await,
        Err(OpError::CategoryRequestNotFound { id }) if id == unknown
    ));
}

#[tokio::test]
async fn a_lapsed_request_takes_no_answer() {
    let (_dir, _path, database, agent) = setup().await;
    let request = ask(&database, &agent, "Coffee", NOW).await;
    let refused =
        approve_category_request(&database, Caller::Owner, id(request), at(NOW + 7 * DAY)).await;
    assert!(matches!(
        refused,
        Err(OpError::CategoryRequestNotWaiting {
            state: RequestState::Lapsed,
            ..
        })
    ));
}

#[tokio::test]
async fn no_agent_key_lists_approves_or_declines_a_request() {
    let (_dir, _path, database, agent) = setup().await;
    let request = ask(&database, &agent, "Coffee", NOW).await;
    for kind in [KeyKind::ReadOnly, KeyKind::Sorter, KeyKind::Full] {
        let caller = || {
            Caller::Agent(Agent {
                id: storage::KeyId(1),
                name: "claude".to_owned(),
                kind,
            })
        };
        assert!(matches!(
            list_category_requests(
                &database,
                caller(),
                ListCategoryRequests::default(),
                at(NOW)
            )
            .await,
            Err(OpError::NotAllowed)
        ));
        assert!(matches!(
            approve_category_request(&database, caller(), id(request), at(NOW)).await,
            Err(OpError::NotAllowed)
        ));
        assert!(matches!(
            decline_category_request(&database, caller(), id(request), at(NOW)).await,
            Err(OpError::NotAllowed)
        ));
    }
    let listed = list_category_requests(
        &database,
        Caller::Owner,
        ListCategoryRequests::default(),
        at(NOW),
    )
    .await
    .unwrap();
    assert_eq!(listed.requests[0].state, RequestState::Waiting);
}

#[tokio::test]
async fn an_agent_cannot_undo_the_batch_that_applied_or_declined_a_request() {
    let (_dir, _path, database, agent) = setup().await;
    let first = ask(&database, &agent, "Coffee", NOW).await;
    let second = ask(&database, &agent, "Rent", NOW).await;
    let approved = approve_category_request(&database, Caller::Owner, id(first), at(NOW))
        .await
        .unwrap();
    let declined = decline_category_request(&database, Caller::Owner, id(second), at(NOW))
        .await
        .unwrap();
    for batch in [approved.batch, declined.batch] {
        for preview in [false, true] {
            let request = UndoRequest { batch, preview };
            assert!(matches!(
                undo(&database, agent.clone(), request, at(NOW)).await,
                Err(OpError::BatchNotUndoable { .. })
            ));
        }
    }
}

#[tokio::test]
async fn requests_are_listed_50_at_a_time_with_the_cursor_of_the_next_page() {
    let (_dir, _path, database, agent) = setup().await;
    for number in 0..51 {
        ask(&database, &agent, &format!("Category {number}"), NOW).await;
    }
    let first = list_category_requests(
        &database,
        Caller::Owner,
        ListCategoryRequests::default(),
        at(NOW),
    )
    .await
    .unwrap();
    assert_eq!(first.requests.len(), 50);
    assert_eq!(first.total, 51);
    assert_eq!(first.cursor, Some(CategoryRequestId(51)));
    let second = list_category_requests(
        &database,
        Caller::Owner,
        ListCategoryRequests {
            cursor: first.cursor,
        },
        at(NOW),
    )
    .await
    .unwrap();
    assert_eq!(second.requests.len(), 1);
    assert_eq!(
        second.requests[0].change,
        CategoryChange::Create {
            name: "Category 50".to_owned(),
            kind: CategoryKind::Spending
        }
    );
    assert_eq!(second.cursor, None);
}

#[tokio::test]
async fn an_agent_reads_each_request_s_state_through_categories_and_rules() {
    let (_dir, _path, database, agent) = setup().await;
    let approved = ask(&database, &agent, "Coffee", NOW).await;
    let declined = ask(&database, &agent, "Rent", NOW).await;
    let lapsed = ask(&database, &agent, "Salary", NOW).await;
    let waiting = ask(&database, &agent, "Gifts", NOW + DAY).await;
    approve_category_request(&database, Caller::Owner, id(approved), at(NOW))
        .await
        .unwrap();
    decline_category_request(&database, Caller::Owner, id(declined), at(NOW))
        .await
        .unwrap();
    let Answer::Listing(listing) = categories_and_rules(
        &database,
        agent,
        CategoriesRequest::default(),
        at(NOW + 7 * DAY),
    )
    .await
    .unwrap() else {
        panic!("a listing");
    };
    let page = listing.request_page.unwrap();
    let states: Vec<_> = page
        .requests
        .iter()
        .map(|request| (request.id, request.state))
        .collect();
    assert_eq!(
        states,
        [
            (approved, RequestState::Approved),
            (declined, RequestState::Declined),
            (lapsed, RequestState::Lapsed),
            (waiting, RequestState::Waiting),
        ]
    );
    assert_eq!(page.requests_total, 4);
    assert_eq!(page.requests_cursor, None);
    assert!(
        listing
            .categories
            .iter()
            .any(|category| category.name == "Coffee")
    );
    let shown = serde_json::to_value(&page.requests[0]).unwrap();
    assert_eq!(
        shown,
        serde_json::json!({
            "id": approved.0,
            "change": "create",
            "name": "Coffee",
            "kind": "spending",
            "state": "approved",
        })
    );
}

#[tokio::test]
async fn categories_and_rules_pages_the_requests_by_their_own_cursor() {
    let (_dir, _path, database, agent) = setup().await;
    for number in 0..51 {
        ask(&database, &agent, &format!("Category {number}"), NOW).await;
    }
    let read = |requests_cursor| {
        let request = CategoriesRequest {
            requests_cursor,
            ..CategoriesRequest::default()
        };
        categories_and_rules(&database, agent.clone(), request, at(NOW))
    };
    let Answer::Listing(first) = read(None).await.unwrap() else {
        panic!("a listing");
    };
    let first = first.request_page.unwrap();
    assert_eq!(first.requests.len(), 50);
    assert_eq!(first.requests_total, 51);
    assert_eq!(first.requests_cursor, Some(CategoryRequestId(51)));
    let Answer::Listing(second) = read(first.requests_cursor).await.unwrap() else {
        panic!("a listing");
    };
    let second = second.request_page.unwrap();
    assert_eq!(second.requests.len(), 1);
    assert_eq!(
        second.requests[0].change,
        CategoryChange::Create {
            name: "Category 50".to_owned(),
            kind: CategoryKind::Spending
        }
    );
    assert_eq!(second.requests_cursor, None);
}

#[tokio::test]
async fn a_sorter_key_lists_categories_and_rules_without_the_category_requests() {
    let (_dir, _path, database, agent) = setup().await;
    ask(&database, &agent, "Coffee", NOW).await;
    let sorter = CreateKeyRequest {
        name: "sorter".to_owned(),
        kind: KeyKind::Sorter,
    };
    let sorter = create_key(&database, Caller::Owner, sorter, at(NOW))
        .await
        .unwrap();
    let sorter = Caller::Agent(Agent {
        id: sorter.id,
        name: sorter.name,
        kind: KeyKind::Sorter,
    });
    let reader = CreateKeyRequest {
        name: "reader".to_owned(),
        kind: KeyKind::ReadOnly,
    };
    let reader = create_key(&database, Caller::Owner, reader, at(NOW))
        .await
        .unwrap();
    let reader = Caller::Agent(Agent {
        id: reader.id,
        name: reader.name,
        kind: KeyKind::ReadOnly,
    });
    let shown = |answer: Answer| serde_json::to_value(answer).unwrap();
    let listed = shown(
        categories_and_rules(
            &database,
            sorter.clone(),
            CategoriesRequest::default(),
            at(NOW),
        )
        .await
        .unwrap(),
    );
    for field in ["requests", "requests_cursor", "requests_total"] {
        assert!(listed.get(field).is_none(), "{field}: {listed}");
    }
    assert!(!listed.to_string().contains("Coffee"), "{listed}");
    assert!(listed["categories"].is_array(), "{listed}");
    for caller in [reader, agent] {
        let listed = shown(
            categories_and_rules(&database, caller, CategoriesRequest::default(), at(NOW))
                .await
                .unwrap(),
        );
        assert_eq!(listed["requests_total"], 1, "{listed}");
        assert_eq!(listed["requests"][0]["name"], "Coffee", "{listed}");
        assert!(listed["requests_cursor"].is_null(), "{listed}");
    }
    let paged = CategoriesRequest {
        requests_cursor: Some(CategoryRequestId(1)),
        ..CategoriesRequest::default()
    };
    assert!(matches!(
        categories_and_rules(&database, sorter, paged, at(NOW)).await,
        Err(OpError::NotAllowed)
    ));
}

#[tokio::test]
async fn the_owner_approves_a_merge_in_an_owner_batch_and_the_answer_names_what_moved() {
    let (_dir, path, database, agent) = setup().await;
    let connection = testing::add_connection(&path, "item-1", "token");
    let account = testing::add_account(&path, connection, "account-1");
    let rule = testing::add_rule(&path, "STARBUCKS", 2);
    let by_rule = testing::add_amount(&path, account, 500, "posted");
    testing::set_by_rule(&path, by_rule, rule);
    let direct = testing::add_amount(&path, account, 700, "posted");
    testing::classify(&path, direct, 2);
    let request = ask_merge(&database, &agent, 2, 1, NOW).await;
    let approved = approve_category_request(&database, Caller::Owner, id(request), at(NOW))
        .await
        .unwrap();
    assert_eq!(approved.category.id, CategoryId(1));
    assert_eq!(
        approved.merged,
        Some(Merged {
            category: CategoryId(2),
            rules: 1,
            transactions: 2,
        })
    );
    let shown = serde_json::to_value(&approved).unwrap();
    assert_eq!(
        shown["merged"],
        serde_json::json!({"category": 2, "rules": 1, "transactions": 2})
    );
    for preview in [false, true] {
        let request = UndoRequest {
            batch: approved.batch,
            preview,
        };
        assert!(matches!(
            undo(&database, agent.clone(), request, at(NOW)).await,
            Err(OpError::BatchNotUndoable { .. })
        ));
    }
    drop(database);
    let batches = testing::batches(&path);
    let applied = &batches[usize::try_from(approved.batch.0 - 1).unwrap()];
    assert_eq!(
        (applied.actor.as_str(), applied.operation.as_str()),
        ("owner", "approve_category_request")
    );
    assert!(
        testing::transactions(&path)
            .iter()
            .all(|stored| stored.category == Some(1))
    );
}

#[tokio::test]
async fn an_approved_rename_answers_with_the_category_and_a_create_answer_holds_no_merge() {
    let (_dir, _path, database, agent) = setup().await;
    let renamed = ask_rename(&database, &agent, 1, "Food", NOW).await;
    let created = ask(&database, &agent, "Coffee", NOW).await;
    let approved = approve_category_request(&database, Caller::Owner, id(renamed), at(NOW))
        .await
        .unwrap();
    assert_eq!(
        (approved.category.id, approved.category.name.as_str()),
        (CategoryId(1), "Food")
    );
    assert_eq!(approved.merged, None);
    let approved = approve_category_request(&database, Caller::Owner, id(created), at(NOW))
        .await
        .unwrap();
    let shown = serde_json::to_value(&approved).unwrap();
    assert!(shown.get("merged").is_none(), "{shown}");
}

#[tokio::test]
async fn an_approval_of_a_request_whose_category_changed_since_is_refused_with_its_code() {
    let (_dir, _path, database, agent) = setup().await;
    let first = ask_rename(&database, &agent, 1, "Food", NOW).await;
    let second = ask_rename(&database, &agent, 1, "Meals", NOW).await;
    let renamed = approve_category_request(&database, Caller::Owner, id(first), at(NOW))
        .await
        .unwrap();
    let refused = approve_category_request(&database, Caller::Owner, id(second), at(NOW)).await;
    match refused {
        Err(error @ OpError::CategoryChanged { category, batch }) => {
            assert_eq!((category, batch), (CategoryId(1), renamed.batch));
            assert_eq!(error.code(), "category_changed");
        }
        other => panic!("{other:?}"),
    }
    decline_category_request(&database, Caller::Owner, id(second), at(NOW))
        .await
        .unwrap();
}

#[tokio::test]
async fn the_owner_list_and_the_agent_read_state_each_change_with_its_categories() {
    let (_dir, _path, database, agent) = setup().await;
    let merged = ask_merge(&database, &agent, 2, 1, NOW).await;
    let renamed = ask_rename(&database, &agent, 3, "Home", NOW).await;
    approve_category_request(&database, Caller::Owner, id(merged), at(NOW))
        .await
        .unwrap();
    let listed = list_category_requests(
        &database,
        Caller::Owner,
        ListCategoryRequests::default(),
        at(NOW),
    )
    .await
    .unwrap();
    let shown = serde_json::to_value(&listed).unwrap();
    assert_eq!(shown["requests"][0]["change"], "merge");
    assert_eq!(shown["requests"][0]["category"], 2);
    assert_eq!(shown["requests"][0]["into"], 1);
    assert_eq!(shown["requests"][0]["category_name"], "Dining out");
    assert_eq!(shown["requests"][0]["into_name"], "Groceries");
    assert_eq!(shown["requests"][0]["state"], "approved");
    assert_eq!(shown["requests"][1]["change"], "rename");
    assert_eq!(shown["requests"][1]["name"], "Home");
    assert_eq!(shown["requests"][1]["category_name"], "Housing");
    assert!(shown["requests"][1].get("into_name").is_none(), "{shown}");
    let Answer::Listing(listing) =
        categories_and_rules(&database, agent, CategoriesRequest::default(), at(NOW))
            .await
            .unwrap()
    else {
        panic!("a listing");
    };
    let page = serde_json::to_value(listing.request_page.unwrap()).unwrap();
    assert_eq!(
        page["requests"],
        serde_json::json!([
            {"id": merged.0, "change": "merge", "category": 2, "into": 1, "state": "approved"},
            {"id": renamed.0, "change": "rename", "category": 3, "name": "Home", "state": "waiting"},
        ])
    );
}
