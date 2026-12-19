//! `wiki.*` and `artifact.*` (TECH_DESIGN §5.6): thin handlers over core. Who may write what is
//! decided in core, which knows the page's author (§22.7).

use std::sync::Arc;

use captain_core::domains::wiki::{
    ArtifactAddParams, ArtifactListParams, ArtifactSetParams, WikiCreateParams, WikiEditParams,
    WikiLinkParams, WikiListParams, WikiSupersedeParams,
};
use captain_protocol::CaptainError;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::domain::{Call, Domain, Registry};
use crate::store::Store;

#[derive(Debug)]
pub struct Wiki {
    store: Arc<Store>,
}

#[derive(Debug, Deserialize)]
struct PageRef {
    id: String,
}

#[derive(Debug, Deserialize)]
struct SearchParams {
    query: String,
    limit: Option<i64>,
}

impl Wiki {
    #[must_use]
    pub fn new(store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self { store })
    }
}

macro_rules! cmd {
    ($reg:expr, $me:expr, $method:literal, $p:ty, $f:ident) => {{
        let me = Arc::clone(&$me);
        $reg.sync($method, move |p: $p, call: &Call| {
            me.store.command(call, |c, ctx| c.$f(ctx, &p))
        })?;
    }};
}

macro_rules! read {
    ($reg:expr, $me:expr, $method:literal, |$c:ident, $p:ident : $pt:ty| $body:expr) => {{
        let me = Arc::clone(&$me);
        $reg.sync($method, move |$p: $pt, _: &Call| {
            me.store
                .query(|$c| -> Result<Value, CaptainError> { $body })
        })?;
    }};
}

impl Domain for Wiki {
    fn name(&self) -> &'static str {
        "wiki"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        read!(reg, self, "wiki.list", |c, p: WikiListParams| Ok(
            json!({ "items": c.wiki_list(&p)? })
        ));
        read!(reg, self, "wiki.show", |c, p: PageRef| Ok(json!(
            c.wiki_show(&p.id)?
        )));
        read!(reg, self, "wiki.search", |c, p: SearchParams| Ok(
            json!({ "items": c.wiki_search(&p.query, p.limit)? })
        ));
        cmd!(reg, self, "wiki.create", WikiCreateParams, wiki_create);
        cmd!(reg, self, "wiki.edit", WikiEditParams, wiki_edit);
        cmd!(
            reg,
            self,
            "wiki.supersede",
            WikiSupersedeParams,
            wiki_supersede
        );
        cmd!(reg, self, "wiki.link", WikiLinkParams, wiki_link);
        cmd!(reg, self, "wiki.unlink", WikiLinkParams, wiki_unlink);
        cmd!(reg, self, "artifact.add", ArtifactAddParams, artifact_add);
        cmd!(reg, self, "artifact.set", ArtifactSetParams, artifact_set);
        read!(reg, self, "artifact.list", |c, p: ArtifactListParams| Ok(
            json!({ "items": c.artifact_list(&p)? })
        ));
        Ok(())
    }
}
