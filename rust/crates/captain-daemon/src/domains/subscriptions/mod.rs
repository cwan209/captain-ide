//! Subscriptions (TECH_DESIGN §14.4–14.5): deterministic routing of source changes. Subscriptions
//! match by code, actions run by code, and an LLM only appears at the end (the agent that is woken).

pub mod coalesce;
pub mod matching;
pub mod pr_links;
