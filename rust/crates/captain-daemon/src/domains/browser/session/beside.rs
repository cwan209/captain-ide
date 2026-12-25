//! What tells elements of one name apart: a page with a "Book" for each course. The refusal said that
//! there are three and not which is which, so every agent looked at the page once more (real
//! verifiers, 12/25).

use serde_json::json;

use super::Session;
use crate::domains::browser::snapshot::Named;
use crate::domains::subscriptions::service::fence;

/// The words of the largest part of the page around the element that has no other one of its name:
/// its card, its row. Where they all stand in one part, the heading above it.
const BESIDE: &str = r"function(name){
  const plain=t=>(t||'').replace(/\s+/g,' ').trim(), low=t=>plain(t).toLowerCase(), want=low(name);
  const called=e=>low(e.getAttribute('aria-label')||e.innerText||e.value)===want;
  const d=this.ownerDocument, tag=this.tagName;
  if(!tag) return '';
  let found='';
  for(let x=this.parentElement;x&&x!==d.body;x=x.parentElement){
    if([...x.querySelectorAll(tag)].some(o=>o!==this&&called(o))) break;
    const own=plain(this.innerText), all=plain(x.innerText);
    if(all.length>400) break;
    const rest=plain(own?all.replace(own,' '):all);
    if(rest) found=rest;
  }
  if(!found) for(const h of d.querySelectorAll('h1,h2,h3,h4,h5,h6,legend,caption')){
    if(h.compareDocumentPosition(this)&Node.DOCUMENT_POSITION_FOLLOWING) found=plain(h.innerText)||found;
  }
  return found.length>60?found.slice(0,60)+'…':found;
}";

/// So many are told apart.
const MOST: usize = 10;

impl Session {
    /// A line for each of `them`, in the order that their numbers count in.
    pub async fn apart(&self, id: &str, them: &[Named]) -> String {
        let same = them.windows(2).all(|w| w[0].name == w[1].name);
        let mut lines = Vec::new();
        for (i, e) in them.iter().take(MOST).enumerate() {
            let r = format!("e{}", e.n);
            let words = if same {
                let Ok((session, node)) = self.backend_of(id, &r) else {
                    continue;
                };
                let name = json!([{ "value": e.name }]);
                let said = self.ask_element(&session, node, &r, BESIDE, name).await;
                said.ok().flatten().unwrap_or_default()
            } else {
                e.name.clone()
            };
            lines.push(format!("#{} {} {words}", i + 1, e.role));
        }
        if them.len() > MOST {
            lines.push(format!("and {} more", them.len() - MOST));
        }
        fence("the page, beside each of them", &lines.join("\n"), 1500)
    }
}
