//! Categories and rules (ADR-0025 decisions 1 and 23): lists the categories that are offered, with their kinds, and the rules in force, with their merchant text only in `bank_text`, or explains why a transaction has its category. The state of category requests arrives with its own ticket. Each read is a line in the log (ADR-0003 decision 7), and the line holds no category name and no bank text.

use super::{Caller, OpError, PAGE, gone};
use crate::storage::{
    Category, CategoryId, Database, Explanation, KeyKind, Rule, RuleId, StorageError, TransactionId,
};

/// The request of `categories_and_rules`. `cursor` pages the categories and `rules_cursor` the rules; without them each list starts at its first item. `explain` asks why a transaction has its category instead, and takes no cursor.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct CategoriesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<CategoryId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) rules_cursor: Option<RuleId>,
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

/// One page of categories and one of rules, each with the cursor of its next page if there is one and how many it holds (ADR-0025 decision 10).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Categories {
    pub(crate) categories: Vec<Category>,
    pub(crate) cursor: Option<CategoryId>,
    pub(crate) total: u64,
    pub(crate) rules: Vec<Rule>,
    pub(crate) rules_cursor: Option<RuleId>,
    pub(crate) rules_total: u64,
}

/// Lists the categories that are offered and the rules in force, 50 of each at a time, in the order made. A read-only, sorter, or full key may list them; only a read-only or full key may ask for an explanation (ADR-0025 decisions 1 and 23).
pub(crate) async fn categories_and_rules(
    database: &Database,
    caller: Caller,
    request: CategoriesRequest,
) -> Result<Answer, OpError> {
    let agent = match caller {
        Caller::Agent(agent) => agent,
        Caller::Owner => return Err(OpError::NotAllowed),
    };
    if let Some(transaction) = request.explain {
        if agent.kind == KeyKind::Sorter {
            return Err(OpError::NotAllowed);
        }
        if request.cursor.is_some() || request.rules_cursor.is_some() {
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
    let (mut categories, total, mut rules, rules_total) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let categories = reader.categories(request.cursor, PAGE + 1)?;
            let rules = reader.rules(request.rules_cursor, PAGE + 1)?;
            Ok::<_, StorageError>((
                categories,
                reader.categories_total()?,
                rules,
                reader.rules_total()?,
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
    let count = categories.len().saturating_add(rules.len());
    tracing::info!(agent = %agent.name, op = "categories_and_rules", count, "read");
    Ok(Answer::Listing(Categories {
        categories,
        cursor,
        total,
        rules,
        rules_cursor,
        rules_total,
    }))
}

#[cfg(test)]
mod tests;
