//! Categories and rules (ADR-0025 decision 1): lists the categories that are offered, with their kinds. Rules, the explanation of a transaction's category, and the state of category requests arrive with their own tickets. Each read is a line in the log (ADR-0003 decision 7), and the line holds no category name.

use super::{Caller, OpError, PAGE, gone};
use crate::storage::{Category, CategoryId, Database, StorageError};

/// The request of `categories_and_rules`. Without a cursor the list starts at the first category.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct CategoriesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<CategoryId>,
}

/// The answer of `categories_and_rules`: one page of categories, the cursor of the next page if there is one, and how many categories are offered (ADR-0025 decision 10).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Categories {
    pub(crate) categories: Vec<Category>,
    pub(crate) cursor: Option<CategoryId>,
    pub(crate) total: u64,
}

/// Lists the categories that are offered, 50 at a time, in the order made. A read-only, sorter, or full key may list them (ADR-0025 decision 1).
pub(crate) async fn categories_and_rules(
    database: &Database,
    caller: Caller,
    request: CategoriesRequest,
) -> Result<Categories, OpError> {
    let agent = match caller {
        Caller::Agent(agent) => agent,
        Caller::Owner => return Err(OpError::NotAllowed),
    };
    let (mut categories, total) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let categories = reader.categories(request.cursor, PAGE + 1)?;
            Ok::<_, StorageError>((categories, reader.categories_total()?))
        })
        .await
        .map_err(gone)??;
    let cursor = if categories.len() > PAGE {
        categories.pop().map(|next| next.id)
    } else {
        None
    };
    tracing::info!(agent = %agent.name, op = "categories_and_rules", count = categories.len(), "read");
    Ok(Categories {
        categories,
        cursor,
        total,
    })
}

#[cfg(test)]
mod tests;
