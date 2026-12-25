//! Looking at a page as a whole (`browser.check`): wait until it is quiet, measure it, picture all
//! of it. Agents did this with sleeps and scripts of their own (264 sleeps in 23 runs, 12/25).

use std::time::{Duration, Instant};

use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Session;
use crate::domains::browser::cdp::CdpEvent;

/// A page that polls or animates without an end is pictured after this.
const QUIET_WITHIN: Duration = Duration::from_secs(6);
const QUIET_AGAIN_WITHIN: Duration = Duration::from_secs(3);

/// Text is still readable in a part this high once a model has scaled the picture down.
const PART: u32 = 1600;
const MAX_PARTS: usize = 5;
/// Shown again in the next picture, so that no line of text is cut in two in both.
const AGAIN: u32 = 80;

/// Whether nothing moved for a moment. A blinking cursor or a spinner has no end: not waited for.
const CALM: &str = r"(async()=>{
  const d=document;
  let changed=false;
  const m=new MutationObserver(()=>{changed=true;});
  m.observe(d,{subtree:true,childList:true,characterData:true,attributes:true});
  await new Promise(r=>setTimeout(r,300));
  m.disconnect();
  return !changed&&d.readyState==='complete'&&d.fonts.status==='loaded'
    &&!d.getAnimations().some(a=>a.playState==='running'&&a.effect&&isFinite(a.effect.getComputedTiming().endTime));
})()";

/// Lazy pictures and sections that fade in come only when scrolled to.
const SCROLL_THROUGH: &str = r"(async()=>{
  const e=document.scrollingElement, from=scrollY;
  for(let y=innerHeight,n=0;e&&y<e.scrollHeight&&n<20;y+=innerHeight,n++){
    scrollTo({top:y,behavior:'instant'});
    await new Promise(r=>setTimeout(r,60));
  }
  scrollTo({top:from,behavior:'instant'});
})()";

/// A box that scrolls by itself hides what does not fit, and the page as a whole looks right: the last
/// column of a table was cut off and nobody saw it (real verifier, 12/25). What stands in such a box is
/// not named again, nor a picture or an ornament that its box only cuts. A box of a few pixels is a text
/// for screen readers. A table with more than eight columns may well have to scroll.
const MEASURE: &str = r"(async()=>{
  const d=document, e=d.scrollingElement||d.documentElement;
  const cut=[d.documentElement,d.body].some(x=>x&&/hidden|clip/.test(getComputedStyle(x).overflowX));
  const bad=await Promise.all([...d.images].filter(i=>i.complete&&i.currentSrc&&!i.naturalWidth).map(i=>i.decode().then(()=>0,()=>1)));
  const inside=[], named=[];
  const cutText=x=>{
    const end=x.getBoundingClientRect().right+3, all=d.createTreeWalker(x,NodeFilter.SHOW_TEXT), r=d.createRange();
    for(let n=0;n<300&&all.nextNode();n++){
      if(!all.currentNode.data.trim()) continue;
      r.selectNodeContents(all.currentNode);
      if(r.getBoundingClientRect().right>end) return true;
    }
    return false;
  };
  const lost=x=>{
    const end=x.getBoundingClientRect().right;
    const tables=x.matches('table')?[x]:[...x.querySelectorAll('table')];
    return Math.max(0,...tables.map(t=>{
      const cells=[...t.rows].map(r=>[...r.cells]).sort((a,b)=>b.length-a.length)[0]||[];
      if(cells.length>8) return 0;
      return cells.filter(c=>{const b=c.getBoundingClientRect(); return b.width>0&&(b.left+b.right)/2>end;}).length;
    }));
  };
  for(const x of d.body?d.body.querySelectorAll('*'):[]){
    const px=x.scrollWidth-x.clientWidth;
    if(px<4||x.clientWidth<40||x.clientHeight<8||/^(input|textarea|select)$/i.test(x.tagName)) continue;
    const how=getComputedStyle(x).overflowX;
    if(how==='visible'||!x.checkVisibility({visibilityProperty:true,opacityProperty:true})||named.some(n=>n.contains(x))) continue;
    if(/hidden|clip/.test(how)&&!cutText(x)) continue;
    named.push(x);
    const text=(x.getAttribute('aria-label')||x.innerText||'').replace(/\s+/g,' ').trim();
    const mark=x.id?'#'+x.id:x.classList.length?'.'+x.classList[0]:'';
    inside.push({element:x.tagName.toLowerCase()+mark+(text?' \''+(text.length>40?text.slice(0,40)+'…':text)+'\'':''),px,columns:lost(x)});
  }
  inside.sort((a,b)=>b.px-a.px);
  return {pageHeight:Math.ceil(Math.max(e.scrollHeight,innerHeight)),
    sideways:cut?0:Math.max(0,e.scrollWidth-e.clientWidth), brokenImages:bad.reduce((a,b)=>a+b,0),
    sidewaysInside:inside.slice(0,8)};
})()";

/// An element with more in it than it shows at its width.
#[derive(Debug, Deserialize, Serialize)]
pub struct Inside {
    pub element: String,
    pub px: u32,
    /// Columns of a table that are out of sight, or more than half. Only for the verdict (`verify/service/cut_off.rs`).
    #[serde(default, skip_serializing)]
    pub columns: u32,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Measured {
    pub page_height: u32,
    pub sideways: u32,
    pub broken_images: u32,
    pub sideways_inside: Vec<Inside>,
}

#[derive(Debug)]
pub struct View {
    pub measured: Measured,
    pub settled: bool,
    /// PNGs, top to bottom.
    pub pictures: Vec<Vec<u8>>,
}

/// What of the page each picture shows, below the first one: from where, and how high.
fn parts(window: u32, page: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut seen = window;
    while seen < page && out.len() + 1 < MAX_PARTS {
        let y = seen.saturating_sub(AGAIN);
        let high = PART.min(page - y);
        out.push((y, high));
        seen = y + high;
    }
    out
}

impl Session {
    async fn eval_later(&self, session: &str, expr: &str) -> Result<Value, CaptainError> {
        let p = json!({ "expression": expr, "returnByValue": true, "awaitPromise": true });
        let r = self
            .until_dialog("Runtime.evaluate", p, Some(session))
            .await?;
        Ok(r.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    /// Follow what the page loads, or stop following it.
    pub async fn follow_requests(&self, id: &str, on: bool) -> Result<(), CaptainError> {
        let (session, _) = self.ready(id)?;
        let method = if on {
            "Network.enable"
        } else {
            "Network.disable"
        };
        self.cdp.call(method, json!({}), Some(&session)).await?;
        self.forget_requests(id);
        Ok(())
    }

    /// Those of the page before.
    pub fn forget_requests(&self, id: &str) {
        if let Some(t) = self.lock().tabs.get_mut(id) {
            t.loading.clear();
        }
    }

    pub(super) fn on_request(&self, ev: &CdpEvent) {
        let of = |key: &str| ev.params.get(key).and_then(Value::as_str).unwrap_or("");
        let mut s = self.lock();
        let Some(t) = s
            .tabs
            .values_mut()
            .find(|t| Some(t.session.as_str()) == ev.session.as_deref())
        else {
            return;
        };
        if ev.method != "Network.requestWillBeSent" {
            t.loading.remove(of("requestId"));
        } else if !matches!(of("type"), "EventSource" | "WebSocket" | "Ping") {
            t.loading.insert(of("requestId").to_owned());
        }
    }

    /// Whether the page came to rest within `within`: loaded, no request under way, nothing moving.
    async fn quiet(&self, id: &str, session: &str, within: Duration) -> Result<bool, CaptainError> {
        let deadline = Instant::now() + within;
        loop {
            let calm = self.eval_later(session, CALM).await? == Value::Bool(true);
            self.ready(id)?;
            let loading = self
                .lock()
                .tabs
                .get(id)
                .is_some_and(|t| !t.loading.is_empty());
            if calm && !loading {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
        }
    }

    /// The page of the tab at its present size, `(width, height)`.
    pub async fn view(&self, id: &str, (width, height): (u32, u32)) -> Result<View, CaptainError> {
        let (session, _) = self.ready(id)?;
        let first = self.quiet(id, &session, QUIET_WITHIN).await?;
        self.eval_later(&session, SCROLL_THROUGH).await?;
        let settled = self.quiet(id, &session, QUIET_AGAIN_WITHIN).await? && first;
        let measured = self.eval_later(&session, MEASURE).await?;
        self.ready(id)?;
        let measured: Measured = serde_json::from_value(measured).unwrap_or_default();
        let mut pictures = vec![self.screenshot(id, false).await?];
        for (y, high) in parts(height, measured.page_height) {
            let clip = json!({ "x": 0, "y": y, "width": width, "height": high, "scale": 1 });
            pictures.push(self.picture_of(&session, clip).await?);
        }
        Ok(View {
            measured,
            settled,
            pictures,
        })
    }

    /// Shows a page that has no address of its own. `at` is its hash; a page of its own each time,
    /// since scripts can't run twice in one.
    pub async fn show_html(&self, id: &str, html: &str, at: &str) -> Result<(), CaptainError> {
        self.navigate(id, &format!("about:blank?{}", rand::random::<u32>()))
            .await?;
        let (session, frame) = self.ready(id)?;
        let to = json!(format!("#{at}"));
        self.eval_later(&session, &format!("void(location.hash={to})"))
            .await?;
        let p = json!({ "frameId": frame, "html": html });
        self.until_dialog("Page.setDocumentContent", p, Some(&session))
            .await?;
        Ok(())
    }

    /// The window's own size again.
    pub async fn unsize(&self, id: &str) -> Result<(), CaptainError> {
        let (session, _) = self.ready(id)?;
        let how = "Emulation.clearDeviceMetricsOverride";
        self.cdp.call(how, json!({}), Some(&session)).await?;
        Ok(())
    }

    /// Every word on the page, as shown and as the snapshot has it (frames, what fields hold).
    pub async fn words(&self, id: &str) -> Result<String, CaptainError> {
        let (session, _) = self.ready(id)?;
        let shown = "document.body?document.body.innerText:''";
        let shown = self.eval_later(&session, shown).await?;
        let (tree, _) = self.snapshot(id).await?;
        Ok(format!("{}\n{tree}", shown.as_str().unwrap_or("")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_page_comes_in_parts_and_an_endless_one_is_cut() {
        assert_eq!(parts(844, 844), []);
        assert_eq!(parts(844, 3000), [(764, 1600), (2284, 716)]);
        assert_eq!(parts(900, 90_000).len(), MAX_PARTS - 1);
    }
}
