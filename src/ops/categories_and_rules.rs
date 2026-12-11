//! Categories and rules (ADR-0025 decisions 1, 13 and 23): lists the categories that are offered, with their kinds, the rules in force, with their merchant text only in `bank_text`, and each category request with its state; or explains why a transaction has its category. Each read is a line in the log (ADR-0003 decision 7), and the line holds no category name and no bank text.

use super::{Caller, OpError, PAGE, gone};
use crate::storage::{
    Category, CategoryChange, CategoryId, CategoryKind, CategoryRequest, CategoryRequestId,
    Database, Explanation, KeyKind, RequestState, Rule, RuleId, StorageError, TransactionId,
};

/// The request of `categories_and_rules`. `cursor` pages the categories, `rules_cursor` the rules, and `requests_cursor` the category requests; without them each list starts at its first item. `explain` asks why a transaction has its category instead, and takes no cursor.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct CategoriesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<CategoryId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) rules_cursor: Option<RuleId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) requests_cursor: Option<CategoryRequestId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) explain: Option<TransactionId>,
}

/// The answer of `categories_and_rules`: the listing, or the explanation asked for.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
pub(crate) enum Answer {
    Listing(Categories),
    Explanation(Explanation),
}

/// One page of categories, one of rules, and, for a read-only or full key, one of category requests, each with the cursor of its next page if there is one and how many it holds (ADR-0025 decision 10).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Categories {
    pub(crate) categories: Vec<Category>,
    pub(crate) cursor: Option<CategoryId>,
    pub(crate) total: u64,
    pub(crate) rules: Vec<Rule>,
    pub(crate) rules_cursor: Option<RuleId>,
    pub(crate) rules_total: u64,
    /// None for a sorter key, whose listing holds no category request (ADR-0005 decision 5); the answer then has none of its fields.
    #[serde(flatten)]
    pub(crate) request_page: Option<RequestPage>,
}

/// One page of category requests.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RequestPage {
    pub(crate) requests: Vec<RequestStatus>,
    pub(crate) requests_cursor: Option<CategoryRequestId>,
    pub(crate) requests_total: u64,
}

/// A category request as an agent reads it: what was asked, and its state (ADR-0009 decision 4).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RequestStatus {
    pub(crate) id: CategoryRequestId,
    pub(crate) change: CategoryChange,
    pub(crate) name: String,
    pub(crate) kind: CategoryKind,
    pub(crate) state: RequestState,
}

impl From<CategoryRequest> for RequestStatus {
    fn from(request: CategoryRequest) -> Self {
        Self {
            id: request.id,
            change: request.change,
            name: request.name,
            kind: request.kind,
            state: request.state,
        }
    }
}

/// Lists the categories that are offered, the rules in force, and the category requests with their states at `now`, 50 of each at a time, in the order made. A read-only, sorter, or full key may list the categories and rules; only a read-only or full key reads the category requests or asks for an explanation (ADR-0025 decisions 1 and 23, ADR-0005 decision 5).
pub(crate) async fn categories_and_rules(
    database: &Database,
    caller: Caller,
    request: CategoriesRequest,
    now: jiff::Timestamp,
) -> Result<Answer, OpError> {
    let agent = match caller {
        Caller::Agent(agent) => agent,
        Caller::Owner => return Err(OpError::NotAllowed),
    };
    if let Some(transaction) = request.explain {
        if agent.kind == KeyKind::Sorter {
            return Err(OpError::NotAllowed);
        }
        if request.cursor.is_some()
            || request.rules_cursor.is_some()
            || request.requests_cursor.is_some()
        {
            return Err(OpError::InvalidRequest);
        }
        let explanation = database
            .read(move |reader| reader.explain(transaction))
            .await
            .map_err(gone)??
            .ok_or(OpError::TransactionNotFound { transaction })?;
        tracing::info!(agent = %agent.name, op = "categories_and_rules", count = 1, "read");
        return Ok(Answer::Explanation(explanation));
    }
    let with_requests = agent.kind != KeyKind::Sorter;
    if !with_requests && request.requests_cursor.is_some() {
        return Err(OpError::NotAllowed);
    }
    let (mut categories, total, mut rules, rules_total, requests) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let categories = reader.categories(request.cursor, PAGE + 1)?;
            let rules = reader.rules(request.rules_cursor, PAGE + 1)?;
            let requests = if with_requests {
                Some((
                    reader.category_requests(request.requests_cursor, PAGE + 1, now)?,
                    reader.category_requests_total()?,
                ))
            } else {
                None
            };
            Ok::<_, StorageError>((
                categories,
                reader.categories_total()?,
                rules,
                reader.rules_total()?,
                requests,
            ))
        })
        .await
        .map_err(gone)??;
    let cursor = if categories.len() > PAGE {
        categories.pop().map(|next| next.id)
    } else {
        None
    };
    let rules_cursor = if rules.len() > PAGE {
        rules.pop().map(|next| next.id)
    } else {
        None
    };
    let request_page = requests.map(|(mut requests, requests_total)| {
        let requests_cursor = if requests.len() > PAGE {
            requests.pop().map(|next| next.id)
        } else {
            None
        };
        RequestPage {
            requests: requests.into_iter().map(RequestStatus::from).collect(),
            requests_cursor,
            requests_total,
        }
    });
    let count = categories
        .len()
        .saturating_add(rules.len())
        .saturating_add(request_page.as_ref().map_or(0, |page| page.requests.len()));
    tracing::info!(agent = %agent.name, op = "categories_and_rules", count, "read");
    Ok(Answer::Listing(Categories {
        categories,
        cursor,
        total,
        rules,
        rules_cursor,
        rules_total,
        request_page,
    }))
}

#[cfg(test)]
mod tests;
